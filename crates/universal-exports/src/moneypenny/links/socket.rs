//! An accepted WebSocket as a link channel: whole binary messages in and out, for the
//! blocking link code that proves the peer and serves its streams.

use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use axum::extract::ws::{Message, WebSocket};
use coqui_transport_web::{Channel, Failure};
use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt, StreamExt};
use tokio::sync::{Notify, mpsc as async_mpsc, watch};

/// Messages read ahead of the link code; past it the socket is not read until it catches up.
const READ_AHEAD: usize = 64;
/// Messages waiting to be written; past it a send waits, then answers [`Failure::NoProgress`].
const WRITE_BEHIND: usize = 64;
/// How long one send waits for room before it answers [`Failure::NoProgress`].
const ROOM_WAIT: Duration = Duration::from_millis(250);
/// How long a full read-ahead holds the socket before it looks again.
const READ_RETRY: Duration = Duration::from_millis(2);

const OPEN: u8 = 0;
/// The peer closed the socket in order.
const ENDED: u8 = 1;
/// The socket failed, or the peer broke the wire.
const BROKEN: u8 = 2;

enum Out {
    Message(Vec<u8>),
    Close,
}

/// A WebSocket of binary messages as a [`Channel`]. The socket is read and written by two tasks
/// on the runtime that accepted it; the channel's own methods block, so the link code that uses
/// it runs on a blocking thread.
pub(crate) struct SocketChannel {
    inbox: Mutex<Receiver<Vec<u8>>>,
    outbox: async_mpsc::Sender<Out>,
    stop: watch::Sender<bool>,
    end: Arc<AtomicU8>,
    max_receive: AtomicUsize,
    max_send: AtomicUsize,
    /// Bytes read from the socket and not yet taken by the link code.
    queued: Arc<AtomicUsize>,
    /// Told each time a message is queued, and when the socket ends.
    arrived: Arc<Notify>,
}

impl SocketChannel {
    /// Takes over `socket` and starts its two tasks. At most `read_ahead_bytes` of what the peer
    /// sent wait unread, and at most `READ_AHEAD` messages; past either the socket is not read
    /// until the link code catches up. Must run inside the runtime.
    pub(crate) fn new(socket: WebSocket, read_ahead_bytes: usize) -> Self {
        let (sink, stream) = socket.split();
        let (in_tx, in_rx) = mpsc::sync_channel(READ_AHEAD);
        let (out_tx, out_rx) = async_mpsc::channel(WRITE_BEHIND);
        let (stop, watching) = watch::channel(false);
        let end = Arc::new(AtomicU8::new(OPEN));
        let (queued, arrived) = (Arc::new(AtomicUsize::new(0)), Arc::new(Notify::new()));
        let reading = Reading {
            inbox: in_tx,
            queued: queued.clone(),
            arrived: arrived.clone(),
            read_ahead_bytes,
        };
        tokio::spawn(read(stream, reading, watching.clone(), end.clone()));
        tokio::spawn(write(sink, out_rx, stop.clone(), end.clone()));
        Self {
            inbox: Mutex::new(in_rx),
            outbox: out_tx,
            stop,
            end,
            max_receive: AtomicUsize::new(usize::MAX),
            max_send: AtomicUsize::new(usize::MAX),
            queued,
            arrived,
        }
    }

    /// Waits up to `within` for the peer to send something, or for the socket to end; true when
    /// there is something to read. Costs no thread while it waits.
    pub(crate) async fn first_message(&self, within: Duration) -> bool {
        let arrived = self.arrived.notified();
        tokio::pin!(arrived);
        arrived.as_mut().enable();
        if self.queued.load(Ordering::SeqCst) > 0 {
            return true;
        }
        tokio::time::timeout(within, arrived).await.is_ok() && !self.finished_empty()
    }

    fn finished_empty(&self) -> bool {
        self.finished() && self.queued.load(Ordering::SeqCst) == 0
    }

    fn finished(&self) -> bool {
        self.end.load(Ordering::SeqCst) != OPEN
    }

    /// Queues `out`, waiting up to `limit` for room.
    fn queue(&self, out: Out, limit: Option<Duration>) -> Result<(), Failure> {
        let started = Instant::now();
        let mut out = out;
        loop {
            if self.finished() {
                return Err(Failure::PathLost);
            }
            match self.outbox.try_send(out) {
                Ok(()) => return Ok(()),
                Err(async_mpsc::error::TrySendError::Closed(_)) => return Err(Failure::PathLost),
                Err(async_mpsc::error::TrySendError::Full(back)) => {
                    out = back;
                    if limit.is_some_and(|limit| started.elapsed() >= limit) {
                        return Err(Failure::Timeout);
                    }
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
        }
    }

    fn check_size(&self, bytes: usize, bound: &AtomicUsize) -> Result<(), Failure> {
        if bytes > bound.load(Ordering::SeqCst) {
            Err(Failure::Protocol)
        } else {
            Ok(())
        }
    }
}

impl Channel for SocketChannel {
    fn send(&self, message: &[u8]) -> Result<(), Failure> {
        self.check_size(message.len(), &self.max_send)?;
        self.queue(Out::Message(message.to_vec()), Some(ROOM_WAIT))
            .map_err(|failure| match failure {
                Failure::Timeout => Failure::NoProgress,
                other => other,
            })
    }

    fn send_timeout(&self, message: &[u8], timeout: Option<Duration>) -> Result<(), Failure> {
        self.check_size(message.len(), &self.max_send)?;
        self.queue(Out::Message(message.to_vec()), timeout)
    }

    fn receive(&self, timeout: Option<Duration>) -> Result<Option<Vec<u8>>, Failure> {
        let inbox = self.inbox.lock().unwrap_or_else(PoisonError::into_inner);
        let received = match timeout {
            Some(timeout) => inbox.recv_timeout(timeout),
            None => inbox.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match received {
            Ok(message) => {
                // Counted by the reading task before it was queued, so it is there to take away.
                self.queued.fetch_sub(message.len(), Ordering::SeqCst);
                if message.len() > self.max_receive.load(Ordering::SeqCst) {
                    drop(inbox);
                    self.close();
                    return Err(Failure::Protocol);
                }
                Ok(Some(message))
            }
            Err(RecvTimeoutError::Timeout) => Err(Failure::Timeout),
            Err(RecvTimeoutError::Disconnected) => {
                if self.end.load(Ordering::SeqCst) == BROKEN {
                    Err(Failure::PathLost)
                } else {
                    Ok(None)
                }
            }
        }
    }

    fn close(&self) {
        // The close goes behind what is queued, so a reason the link just sent still leaves; a
        // full queue is cut off instead.
        if self.outbox.try_send(Out::Close).is_err() {
            let _ = self.stop.send(true);
        }
        self.end
            .compare_exchange(OPEN, ENDED, Ordering::SeqCst, Ordering::SeqCst)
            .ok();
    }

    fn set_max_message(&self, bytes: usize) {
        self.max_receive.store(bytes, Ordering::SeqCst);
        self.max_send.store(bytes, Ordering::SeqCst);
    }

    fn set_max_receive(&self, bytes: usize) {
        self.max_receive.store(bytes, Ordering::SeqCst);
    }

    fn set_max_send(&self, bytes: usize) {
        self.max_send.store(bytes, Ordering::SeqCst);
    }

    fn is_closed(&self) -> bool {
        self.finished()
    }
}

/// Where the reading task puts what the peer sent, and how much it may leave unread.
struct Reading {
    inbox: SyncSender<Vec<u8>>,
    queued: Arc<AtomicUsize>,
    arrived: Arc<Notify>,
    read_ahead_bytes: usize,
}

/// Reads the socket into the inbox until it ends or the channel is stopped.
async fn read(
    mut stream: SplitStream<WebSocket>,
    reading: Reading,
    mut stop: watch::Receiver<bool>,
    end: Arc<AtomicU8>,
) {
    let Reading {
        inbox,
        queued,
        arrived,
        read_ahead_bytes,
    } = reading;
    let outcome = loop {
        let next = tokio::select! {
            _ = stop.changed() => break ENDED,
            next = stream.next() => next,
        };
        match next {
            Some(Ok(Message::Binary(bytes))) => {
                let mut message = bytes.to_vec();
                let length = message.len();
                // What waits unread is bounded in bytes as well as in messages.
                while queued.load(Ordering::SeqCst) >= read_ahead_bytes {
                    if *stop.borrow() {
                        finish(&end, ENDED);
                        arrived.notify_one();
                        return;
                    }
                    tokio::time::sleep(READ_RETRY).await;
                }
                queued.fetch_add(length, Ordering::SeqCst);
                loop {
                    match inbox.try_send(message) {
                        Ok(()) => {
                            arrived.notify_one();
                            break;
                        }
                        Err(TrySendError::Full(back)) => {
                            message = back;
                            if *stop.borrow() {
                                finish(&end, ENDED);
                                arrived.notify_one();
                                return;
                            }
                            tokio::time::sleep(READ_RETRY).await;
                        }
                        Err(TrySendError::Disconnected(_)) => {
                            finish(&end, ENDED);
                            arrived.notify_one();
                            return;
                        }
                    }
                }
            }
            Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
            Some(Ok(Message::Close(_))) | None => break ENDED,
            // Text is not the link's wire, and a failed read is a lost socket.
            Some(Ok(Message::Text(_)) | Err(_)) => break BROKEN,
        }
    };
    finish(&end, outcome);
    arrived.notify_one();
}

/// Writes queued messages to the socket until it ends, then closes it.
async fn write(
    mut sink: SplitSink<WebSocket, Message>,
    mut outbox: async_mpsc::Receiver<Out>,
    stop: watch::Sender<bool>,
    end: Arc<AtomicU8>,
) {
    let mut watching = stop.subscribe();
    loop {
        let next = tokio::select! {
            _ = watching.changed() => break,
            next = outbox.recv() => next,
        };
        match next {
            Some(Out::Message(bytes)) => {
                if sink.send(Message::Binary(bytes.into())).await.is_err() {
                    finish(&end, BROKEN);
                    break;
                }
            }
            Some(Out::Close) | None => break,
        }
    }
    let _ = sink.send(Message::Close(None)).await;
    let _ = sink.close().await;
    finish(&end, ENDED);
    let _ = stop.send(true);
}

/// Records how the socket ended, unless it already says.
fn finish(end: &AtomicU8, outcome: u8) {
    let _ = end.compare_exchange(OPEN, outcome, Ordering::SeqCst, Ordering::SeqCst);
}
