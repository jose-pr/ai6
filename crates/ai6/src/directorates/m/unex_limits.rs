//! The bounds and pace of Universal Exports that the `unex` record sets, one table per area:
//! `[gateway]`, `[controls]`, `[timeline]`, `[search]`, `[attach]`, `[login]` and `[text]`. Each default is the value
//! applied when the record says nothing, and the record applies at restart.
//!
//! Counts and sizes are [`Limit`]s and ceilings on durations are [`TimeLimit`]s: `null` (or
//! `"none"` in TOML) takes the bound away. Other durations are [`Seconds`], whole or
//! fractional.

use guatiao::{FromValue, Schema, ToValue};

use crate::bounds::{Limit, Seconds, TimeLimit};

const KIB: u64 = 1024;
const MIB: u64 = 1024 * 1024;
const DAY: u64 = 24 * 60 * 60;

/// Every table of the `unex` record that bounds or paces the gateway.
#[non_exhaustive]
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UnexLimits {
    /// `[gateway]`: live Runs, connections and frames.
    pub gateway: UnexGatewayLimits,
    /// `[controls]`: the operator controls waiting for a Station.
    pub controls: ControlLimits,
    /// `[timeline]`: a Mission's timeline pages.
    pub timeline: UnexTimelineLimits,
    /// `[search]`: searching Missions.
    pub search: UnexSearchLimits,
    /// `[attach]`: people attached to a Run through the gateway.
    pub attach: UnexAttachLimits,
    /// `[login]`: how password and key tries are told apart and counted.
    pub login: LoginTable,
    /// `[text]`: the longest single request fields.
    pub text: TextLimits,
    /// `[pairing]`: operator pairing requests relayed through the gateway.
    pub pairing: UnexPairingLimits,
    /// `[secret_prompts]`: the device keys of the people who answer secret prompts.
    pub secret_prompts: UnexSecretPromptLimits,
}

/// `[gateway]`.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, ToValue, FromValue, Schema)]
#[map(deny_unknown_fields)]
pub struct UnexGatewayLimits {
    /// Live Runs.
    #[schema(title = "Live Runs")]
    #[map(default = UnexGatewayLimits::default().runs)]
    pub runs: Limit,
    /// Runs the Mission board lists from the Registry's records, the most recently updated
    /// ones; a Run still live is always listed.
    #[schema(title = "Runs on the Mission board")]
    #[map(default = UnexGatewayLimits::default().board_runs)]
    pub board_runs: Limit,
    /// Simultaneous browser connections to one Run.
    #[schema(title = "Browser connections per Run")]
    #[map(default = UnexGatewayLimits::default().clients_per_run)]
    pub clients_per_run: Limit,
    /// Value frames kept per Run for a client that joins late.
    #[schema(title = "Frames kept for a late client")]
    #[map(default = UnexGatewayLimits::default().scrollback_events)]
    pub scrollback_events: Limit,
    /// Bytes of one WebSocket or ingress frame. A Station is told at registration how much terminal
    /// output that leaves room for, and splits longer output to fit.
    #[schema(title = "Largest frame", format = "bytes")]
    #[map(default = UnexGatewayLimits::default().frame_bytes)]
    pub frame_bytes: Limit,
    /// Browser input frames accepted per connection per second.
    #[schema(title = "Browser input frames a second")]
    #[map(default = UnexGatewayLimits::default().input_frames_per_second)]
    pub input_frames_per_second: Limit,
    /// Capacity of the queue between the gateway and its Stations, at least 1.
    #[schema(title = "Queue to the Stations")]
    #[map(default = UnexGatewayLimits::default().input_queue)]
    pub input_queue: u64,
    /// Capacity of each per-Run viewer queue, at least 1.
    #[schema(title = "Queue per Run viewer")]
    #[map(default = UnexGatewayLimits::default().fanout)]
    pub fanout: u64,
    /// Bytes the gateway may hold in buffers across every Run and connection; the configuration
    /// is refused when its limits could exceed it.
    #[schema(title = "All the gateway's buffers", format = "bytes")]
    #[map(default = UnexGatewayLimits::default().buffer_budget_bytes)]
    pub buffer_budget_bytes: Limit,
    /// Browser connections the gateway keeps slots for; the configuration is refused when its
    /// Runs times connections per Run could exceed it.
    #[schema(title = "Browser connection slots")]
    #[map(default = UnexGatewayLimits::default().client_slots)]
    pub client_slots: Limit,
    /// Seconds an attach token lives, more than 0.
    #[schema(title = "An attach token lasts")]
    #[map(default = UnexGatewayLimits::default().attach_token_ttl)]
    pub attach_token_ttl: Seconds,
    /// Seconds a terminal write lease lives, more than 0.
    #[schema(title = "A terminal write lease lasts")]
    #[map(default = UnexGatewayLimits::default().write_lease_ttl)]
    pub write_lease_ttl: Seconds,
    /// Characters the Station token holds at least; a smaller value is looser.
    #[schema(title = "Shortest Station token", format = "bytes")]
    #[map(default = UnexGatewayLimits::default().station_token_min_bytes)]
    pub station_token_min_bytes: u64,
    /// Bytes of the public origin.
    #[schema(title = "Longest public origin", format = "bytes")]
    #[map(default = UnexGatewayLimits::default().origin_bytes)]
    pub origin_bytes: Limit,
    /// Seconds a sign-in that names no lifetime gets, and each renewal gives from then, more than 0
    /// and within `access_token_max_ttl`; longer is looser.
    #[schema(title = "A sign-in lasts")]
    #[map(default = UnexGatewayLimits::default().access_token_ttl)]
    pub access_token_ttl: Seconds,
    /// The longest lifetime a request for a token may name, in seconds.
    #[schema(title = "Longest token a request may ask for")]
    #[map(default = UnexGatewayLimits::default().access_token_max_ttl)]
    pub access_token_max_ttl: TimeLimit,
    /// Seconds a sign-in may go without a renewal before it ends; each renewal, which an open app
    /// makes while its person works, moves the deadline on. A token lasts the shorter of this and
    /// `access_token_ttl`. `"none"` turns the idle limit off.
    #[schema(title = "Idle sign-in ends after")]
    #[map(default = UnexGatewayLimits::default().session_idle)]
    pub session_idle: TimeLimit,
    /// How long renewing keeps a sign-in going, in seconds from when it was made; the password is not
    /// asked again until then. `0` turns renewal off, `"none"` (the default) lets it run on while the
    /// person keeps working.
    #[schema(title = "Longest renewed sign-in")]
    #[map(default = UnexGatewayLimits::default().session_max)]
    pub session_max: TimeLimit,
    /// Whether a browser's sign-in also gets an HttpOnly cookie, so a reload signs it back in up
    /// to `session_max` after signing in; with `false`, or `session_max` at `0`, a sign-in lives
    /// in the app's memory alone.
    #[schema(title = "Keep a browser's sign-in in a cookie")]
    #[map(default = UnexGatewayLimits::default().session_cookie)]
    pub session_cookie: bool,
    /// Seconds between audit records of one person's reads of one resource allowed only by one
    /// compartment; the app polls, so `0` writes one for every read.
    #[schema(title = "Between audit records of a compartment read")]
    #[map(default = UnexGatewayLimits::default().compartment_audit)]
    pub compartment_audit: Seconds,
    /// Bytes the write buffer of a browser's socket holds at least, whatever `frame_bytes`
    /// (it holds twice that when that is more).
    #[schema(title = "Smallest socket write buffer", format = "bytes")]
    #[map(default = UnexGatewayLimits::default().socket_buffer_bytes)]
    pub socket_buffer_bytes: Limit,
    /// Browser Noise keys one sign-in may pair.
    #[schema(title = "Browser keys per sign-in")]
    #[map(default = UnexGatewayLimits::default().browser_keys_per_sign_in)]
    pub browser_keys_per_sign_in: Limit,
    /// Browser links served at once that have proven a paired key.
    #[schema(title = "Proven browser links at once")]
    #[map(default = UnexGatewayLimits::default().browser_links)]
    pub browser_links: Limit,
    /// Browser links held at once that have not yet proven a paired key. They never take a
    /// place from a proven link, so strangers cannot starve a signed-in browser.
    #[schema(title = "Unproven browser links at once")]
    #[map(default = UnexGatewayLimits::default().browser_unproven_links)]
    pub browser_unproven_links: Limit,
    /// Unproven browser links one client address may hold at once. Behind a front proxy the
    /// address is the one `client_address_header` names.
    #[schema(title = "Unproven browser links per address")]
    #[map(default = UnexGatewayLimits::default().browser_unproven_per_address)]
    pub browser_unproven_per_address: Limit,
    /// Proven browser links one sign-in may hold at once.
    #[schema(title = "Browser links per sign-in")]
    #[map(default = UnexGatewayLimits::default().browser_links_per_sign_in)]
    pub browser_links_per_sign_in: Limit,
    /// Seconds a browser link has, from its first byte, to prove its key and name its sign-in
    /// before it is dropped; one deadline for the whole of it. Longer is looser.
    #[schema(title = "A browser link must prove itself within")]
    #[map(default = UnexGatewayLimits::default().browser_proof_wait)]
    pub browser_proof_wait: Seconds,
    /// Streams one browser link can open at once.
    #[schema(title = "Streams per browser link")]
    #[map(default = UnexGatewayLimits::default().browser_streams)]
    pub browser_streams: Limit,
    /// Station links served at once that have proved the key their Station enrolled. A Station
    /// holds one: a new link of the same Station takes the place of its old one.
    #[schema(title = "Proven Station links at once")]
    #[map(default = UnexGatewayLimits::default().station_links)]
    pub station_links: Limit,
    /// Station links held at once that have not yet proved a key. They never take a place from a
    /// proven link.
    #[schema(title = "Unproven Station links at once")]
    #[map(default = UnexGatewayLimits::default().station_unproven_links)]
    pub station_unproven_links: Limit,
    /// Seconds a Station link has, from its first byte, to prove its key and name its Station
    /// before it is dropped; one deadline for the whole of it.
    #[schema(title = "A Station link must prove itself within")]
    #[map(default = UnexGatewayLimits::default().station_proof_wait)]
    pub station_proof_wait: Seconds,
    /// Seconds between the gateway's checks that a Station's link may still be served: that its
    /// key is still the one enrolled and that no newer link of the Station has taken its place.
    /// A link that fails the check ends within this time.
    #[schema(title = "Check a Station link every")]
    #[map(default = UnexGatewayLimits::default().station_recheck)]
    pub station_recheck: Seconds,
    /// Seconds the gateway's copy of the Station enrolments may go without a successful read of
    /// the Registry before every Station link it serves ends: a link is served only on what the
    /// Registry said lately. At least `station_recheck`; longer is looser.
    #[schema(title = "A Station link needs a Registry read within")]
    #[map(default = UnexGatewayLimits::default().station_link_staleness)]
    pub station_link_staleness: Seconds,
    /// Seconds between the gateway's heartbeats on a Station link; a link that answers none
    /// within `station_link_heartbeat_misses` of them is taken as lost and ends.
    #[schema(title = "Heartbeat on a Station link")]
    #[map(default = UnexGatewayLimits::default().station_link_heartbeat)]
    pub station_link_heartbeat: Seconds,
    /// Heartbeats a Station link may miss before it is taken as lost.
    #[schema(title = "Heartbeats a Station link may miss")]
    #[map(default = UnexGatewayLimits::default().station_link_heartbeat_misses)]
    pub station_link_heartbeat_misses: u32,
}

impl Default for UnexGatewayLimits {
    fn default() -> Self {
        Self {
            runs: Limit::at(16),
            board_runs: Limit::at(2_000),
            clients_per_run: Limit::at(12),
            scrollback_events: Limit::at(64),
            frame_bytes: Limit::at(256 * KIB),
            input_frames_per_second: Limit::at(40),
            input_queue: 64,
            fanout: 8,
            buffer_budget_bytes: Limit::at(512 * MIB),
            client_slots: Limit::at(100_000),
            attach_token_ttl: Seconds::new(300),
            write_lease_ttl: Seconds::new(30),
            station_token_min_bytes: 32,
            origin_bytes: Limit::at(2048),
            access_token_ttl: Seconds::new(3_600),
            access_token_max_ttl: TimeLimit::secs(DAY),
            session_idle: TimeLimit::secs(1_800),
            session_max: TimeLimit::UNBOUNDED,
            session_cookie: true,
            compartment_audit: Seconds::new(60),
            socket_buffer_bytes: Limit::at(256 * KIB),
            browser_keys_per_sign_in: Limit::at(16),
            browser_links: Limit::at(64),
            browser_unproven_links: Limit::at(8),
            browser_unproven_per_address: Limit::at(2),
            browser_links_per_sign_in: Limit::at(4),
            browser_proof_wait: Seconds::new(10),
            browser_streams: Limit::at(8),
            station_links: Limit::at(64),
            station_unproven_links: Limit::at(8),
            station_proof_wait: Seconds::new(10),
            station_recheck: Seconds::new(1),
            station_link_staleness: Seconds::new(3),
            station_link_heartbeat: Seconds::new(15),
            station_link_heartbeat_misses: 3,
        }
    }
}

/// `[controls]`.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, ToValue, FromValue, Schema)]
#[map(deny_unknown_fields)]
pub struct ControlLimits {
    /// Controls held for status reads and replays; past it the oldest closed one goes, or the control
    /// is refused.
    #[schema(title = "Controls held")]
    #[map(default = ControlLimits::default().controls)]
    pub controls: Limit,
    /// Controls one Station may have open.
    #[schema(title = "Open controls per Station")]
    #[map(default = ControlLimits::default().pending_per_station)]
    pub pending_per_station: Limit,
    /// Seconds an open control waits for its Station before it expires.
    #[schema(title = "An open control waits")]
    #[map(default = ControlLimits::default().ttl)]
    pub ttl: Seconds,
    /// Seconds a Station's poll waits for a control when it names no wait.
    #[schema(title = "A Station's poll waits")]
    #[map(default = ControlLimits::default().poll_wait)]
    pub poll_wait: Seconds,
    /// The longest wait a Station's poll may ask for, in seconds.
    #[schema(title = "Longest poll a Station may ask for")]
    #[map(default = ControlLimits::default().max_poll_wait)]
    pub max_poll_wait: TimeLimit,
    /// Bytes of an idempotency key.
    #[schema(title = "Longest idempotency key", format = "bytes")]
    #[map(default = ControlLimits::default().idempotency_key_bytes)]
    pub idempotency_key_bytes: Limit,
    /// Characters of an operator's reason; longer text is cut.
    #[schema(title = "Longest operator reason")]
    #[map(default = ControlLimits::default().reason_chars)]
    pub reason_chars: Limit,
}

impl Default for ControlLimits {
    fn default() -> Self {
        Self {
            controls: Limit::at(1_024),
            pending_per_station: Limit::at(64),
            ttl: Seconds::new(120),
            poll_wait: Seconds::new(1),
            max_poll_wait: TimeLimit::secs(25),
            idempotency_key_bytes: Limit::at(128),
            reason_chars: Limit::at(512),
        }
    }
}

/// `[attach]`: people attached to a Run through the gateway.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, ToValue, FromValue, Schema)]
#[map(deny_unknown_fields)]
pub struct UnexAttachLimits {
    /// People attached to one Run at once.
    #[schema(title = "People attached to a Run")]
    #[map(default = UnexAttachLimits::default().clients)]
    pub clients: Limit,
    /// Requests of attached people waiting for their Station to take them, for each Station.
    #[schema(title = "Requests waiting for a Station")]
    #[map(default = UnexAttachLimits::default().queue)]
    pub queue: Limit,
    /// Frames queued for one attached person's socket; one who falls further behind is let go and may
    /// attach again.
    #[schema(title = "Frames queued for one person")]
    #[map(default = UnexAttachLimits::default().backlog)]
    pub backlog: Limit,
    /// Bytes of one prompt.
    #[schema(title = "Longest prompt", format = "bytes")]
    #[map(default = UnexAttachLimits::default().prompt_bytes)]
    pub prompt_bytes: Limit,
    /// Bytes a frame may hold beyond the largest prompt written out in JSON (six bytes for each byte
    /// of the prompt, at worst): what a hello, an answer or any other frame needs.
    #[schema(title = "Slack of a frame", format = "bytes")]
    #[map(default = UnexAttachLimits::default().frame_slack)]
    pub frame_slack: Limit,
    /// Bytes the socket takes of one frame before it is closed. A frame past what a prompt within
    /// `prompt_bytes` takes, and within this, is answered with an error and the socket stays open.
    #[schema(title = "Largest frame the socket takes", format = "bytes")]
    #[map(default = UnexAttachLimits::default().socket_bytes)]
    pub socket_bytes: Limit,
    /// Seconds a socket may take to say who it is.
    #[schema(title = "Longest wait for a hello")]
    #[map(default = UnexAttachLimits::default().hello_timeout)]
    pub hello_timeout: Seconds,
    /// The longest wait a Station's poll for requests may ask for, in seconds.
    #[schema(title = "Longest poll a Station may ask for")]
    #[map(default = UnexAttachLimits::default().max_wait)]
    pub max_wait: Seconds,
    /// Seconds a Station's poll waits when it names no wait.
    #[schema(title = "A Station's poll waits")]
    #[map(default = UnexAttachLimits::default().poll_wait)]
    pub poll_wait: Seconds,
    /// Seconds between looks at whether an attached person's sign-in and right to converse stand; one
    /// who no longer holds them stops receiving.
    #[schema(title = "Sign-in and role checked every")]
    #[map(default = UnexAttachLimits::default().recheck_every)]
    pub recheck_every: Seconds,
    /// Seconds a detach waits for the Station to answer the prompts the person made just before it,
    /// so a prompt followed at once by a detach is not lost; one still unanswered when it ends is
    /// told as an error. `none` waits until the Station answers.
    #[schema(title = "Detach waits for the Station")]
    #[map(default = UnexAttachLimits::default().detach_wait)]
    pub detach_wait: TimeLimit,
}

impl Default for UnexAttachLimits {
    fn default() -> Self {
        Self {
            clients: Limit::at(16),
            queue: Limit::at(256),
            backlog: Limit::at(1_024),
            prompt_bytes: Limit::at(16 * KIB),
            frame_slack: Limit::at(4 * KIB),
            socket_bytes: Limit::at(MIB),
            hello_timeout: Seconds::new(10),
            max_wait: Seconds::new(25),
            poll_wait: Seconds::new(1),
            recheck_every: Seconds::new(30),
            detach_wait: TimeLimit::secs(30),
        }
    }
}

/// `[timeline]`.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, ToValue, FromValue, Schema)]
#[map(deny_unknown_fields)]
pub struct UnexTimelineLimits {
    /// Items in a page when the request names no limit, at least 1.
    #[schema(title = "Items in a page")]
    #[map(default = UnexTimelineLimits::default().page)]
    pub page: u64,
    /// The most items a page may ask for.
    #[schema(title = "Most items a page may ask for")]
    #[map(default = UnexTimelineLimits::default().max_page)]
    pub max_page: Limit,
    /// Characters of one item's text; longer text is cut.
    #[schema(title = "Longest item text")]
    #[map(default = UnexTimelineLimits::default().text_chars)]
    pub text_chars: Limit,
    /// Records in a page of the audit log when the request names no limit, at least 1.
    #[schema(title = "Audit records in a page")]
    #[map(default = UnexTimelineLimits::default().audit_page)]
    pub audit_page: u64,
    /// The most records a page of the audit log may ask for.
    #[schema(title = "Most audit records a page may ask for")]
    #[map(default = UnexTimelineLimits::default().max_audit_page)]
    pub max_audit_page: Limit,
    /// Items the attention summary lists; past it the oldest go, and the summary says so.
    #[schema(title = "Attention items listed")]
    #[map(default = UnexTimelineLimits::default().attention_items)]
    pub attention_items: Limit,
    /// How far back, in seconds, the attention summary looks for a condition that has since
    /// passed, such as a refused configuration a later revision replaced. `"none"` looks as far
    /// as the audit log goes.
    #[schema(title = "Past conditions the attention summary shows")]
    #[map(default = UnexTimelineLimits::default().attention_history)]
    pub attention_history: TimeLimit,
}

impl Default for UnexTimelineLimits {
    fn default() -> Self {
        Self {
            page: 50,
            max_page: Limit::at(200),
            text_chars: Limit::at(256),
            audit_page: 100,
            max_audit_page: Limit::at(500),
            attention_items: Limit::at(100),
            attention_history: TimeLimit::secs(7 * DAY),
        }
    }
}

/// `[search]`: how many Missions a search returns and how much of the Registry it reads.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, ToValue, FromValue, Schema)]
#[map(deny_unknown_fields)]
pub struct UnexSearchLimits {
    /// Missions in a page when the request names no limit, at least 1.
    #[schema(title = "Missions in a page")]
    #[map(default = UnexSearchLimits::default().page)]
    pub page: u64,
    /// The most Missions a page may ask for.
    #[schema(title = "Most Missions a page may ask for")]
    #[map(default = UnexSearchLimits::default().max_page)]
    pub max_page: Limit,
    /// The most briefs one search reads from the Registry; a Mission beyond them is not found.
    #[schema(title = "Briefs one search reads")]
    #[map(default = UnexSearchLimits::default().scan)]
    pub scan: Limit,
    /// The most bytes any one search filter may carry.
    #[schema(title = "Longest search filter", format = "bytes")]
    #[map(default = UnexSearchLimits::default().filter_bytes)]
    pub filter_bytes: Limit,
}

impl Default for UnexSearchLimits {
    fn default() -> Self {
        Self {
            page: 25,
            max_page: Limit::at(200),
            scan: Limit::at(20_000),
            filter_bytes: Limit::at(256),
        }
    }
}

/// `[login]`. The tries allowed are the flat `login_tries_per_address` and
/// `login_tries_per_name`.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, ToValue, FromValue, Schema)]
#[map(deny_unknown_fields)]
pub struct LoginTable {
    /// Bytes of an account name the tries are counted under; longer names are cut.
    #[schema(title = "Longest account name counted", format = "bytes")]
    #[map(default = LoginTable::default().name_bytes)]
    pub name_bytes: Limit,
    /// Tries between sweeps that forget old counters, at least 1.
    #[schema(title = "Tries between sweeps of old counters")]
    #[map(default = LoginTable::default().forget_every)]
    pub forget_every: u64,
    /// Seconds one client address's tries are counted over.
    #[schema(title = "One address's tries are counted over")]
    #[map(default = LoginTable::default().address_window)]
    pub address_window: Seconds,
    /// Seconds one account name's tries are counted over.
    #[schema(title = "One account name's tries are counted over")]
    #[map(default = LoginTable::default().name_window)]
    pub name_window: Seconds,
    /// Seconds a sign-in that has passed its first step waits for the next one.
    #[schema(title = "A sign-in waits for its next step")]
    #[map(default = LoginTable::default().pending_seconds)]
    pub pending_seconds: Seconds,
    /// Tries at the next step one waiting sign-in allows before it ends; every try is also
    /// counted against the account.
    #[schema(title = "Tries at a waiting sign-in's next step")]
    #[map(default = LoginTable::default().pending_tries)]
    pub pending_tries: u64,
    /// Seconds a sign-in stays fresh enough to replace its person's second factor without a
    /// code from the one they have.
    #[schema(title = "A sign-in may replace a second factor for")]
    #[map(default = LoginTable::default().enrol_fresh_seconds)]
    pub enrol_fresh_seconds: Seconds,
    /// The most certificate pins, and the most certificate-field entries, one account may hold.
    #[schema(title = "Pins one account may hold")]
    #[map(default = LoginTable::default().max_pins)]
    pub max_pins: u64,
}

impl Default for LoginTable {
    fn default() -> Self {
        Self {
            name_bytes: Limit::at(64),
            forget_every: 256,
            address_window: Seconds::new(60),
            name_window: Seconds::new(600),
            pending_seconds: Seconds::new(300),
            pending_tries: 5,
            enrol_fresh_seconds: Seconds::new(300),
            max_pins: 4,
        }
    }
}

/// `[text]`.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, ToValue, FromValue, Schema)]
#[map(deny_unknown_fields)]
pub struct TextLimits {
    /// Characters of the reason that lowers an Agent's clearance.
    #[schema(title = "Longest reason for lowering a clearance")]
    #[map(default = TextLimits::default().agent_reason_chars)]
    pub agent_reason_chars: Limit,
    /// The longest a green ink grant or a clearance may last, in seconds.
    #[schema(title = "Longest green ink grant or clearance")]
    #[map(default = TextLimits::default().green_ink_max_grant)]
    pub green_ink_max_grant: TimeLimit,
    /// Characters of a green ink note.
    #[schema(title = "Longest green ink note")]
    #[map(default = TextLimits::default().green_ink_note_chars)]
    pub green_ink_note_chars: Limit,
    /// How far back the list of expired green ink requests reaches when it is not told.
    #[schema(title = "Expired green ink listed by default")]
    #[map(default = TextLimits::default().green_ink_expired_window)]
    pub green_ink_expired_window: TimeLimit,
    /// Characters of the reason for a held brief's decision.
    #[schema(title = "Longest reason for a held brief's decision")]
    #[map(default = TextLimits::default().held_reason_chars)]
    pub held_reason_chars: Limit,
    /// Bytes of a roster record's target line; longer text is cut.
    #[schema(title = "Longest roster target line", format = "bytes")]
    #[map(default = TextLimits::default().roster_target_bytes)]
    pub roster_target_bytes: Limit,
    /// Bytes of a roster record's key.
    #[schema(title = "Longest roster key", format = "bytes")]
    #[map(default = TextLimits::default().roster_key_bytes)]
    pub roster_key_bytes: Limit,
    /// Bytes of a role name, an Operation ID or an account name in the access and account routes.
    #[schema(title = "Longest role, Operation or account name", format = "bytes")]
    #[map(default = TextLimits::default().access_name_bytes)]
    pub access_name_bytes: Limit,
    /// Characters of the title of a Mission a person starts.
    #[schema(title = "Longest Mission title")]
    #[map(default = TextLimits::default().mission_title_chars)]
    pub mission_title_chars: Limit,
    /// Bytes of the instructions of a Mission a person starts.
    #[schema(title = "Longest Mission instructions", format = "bytes")]
    #[map(default = TextLimits::default().mission_prompt_bytes)]
    pub mission_prompt_bytes: Limit,
    /// Bytes of one document's Markdown (a brief, a green ink request, a held brief, a review, a
    /// charge's report or a Report); the author's body is cut to fit after the frontmatter.
    #[schema(title = "Longest document", format = "bytes")]
    #[map(default = TextLimits::default().document_bytes)]
    pub document_bytes: Limit,
    /// References resolved in one document; those past it stay plain text.
    #[schema(title = "References resolved in a document")]
    #[map(default = TextLimits::default().document_references)]
    pub document_references: Limit,
    /// Seconds a document waits for the Headquarters Station to name the boards of the Sources a
    /// Mission or Operation reference leads to; past it the reference carries none.
    #[schema(title = "A document waits for boards")]
    #[map(default = TextLimits::default().document_board_wait)]
    pub document_board_wait: Seconds,
}

impl Default for TextLimits {
    fn default() -> Self {
        Self {
            agent_reason_chars: Limit::at(512),
            green_ink_max_grant: TimeLimit::secs(365 * DAY),
            green_ink_note_chars: Limit::at(1_024),
            green_ink_expired_window: TimeLimit::secs(30 * DAY),
            held_reason_chars: Limit::at(1_024),
            roster_target_bytes: Limit::at(512),
            roster_key_bytes: Limit::at(128),
            access_name_bytes: Limit::at(128),
            mission_title_chars: Limit::at(512),
            mission_prompt_bytes: Limit::at(64 * KIB),
            document_bytes: Limit::at(MIB),
            document_references: Limit::at(256),
            document_board_wait: Seconds::new(5),
        }
    }
}

/// `[pairing]`: operator pairing requests relayed through the gateway.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, ToValue, FromValue, Schema)]
#[map(deny_unknown_fields)]
pub struct UnexPairingLimits {
    /// Operator pairing requests waiting for one Station at once.
    #[schema(title = "Pairing requests per Station")]
    #[map(default = UnexPairingLimits::default().pending_per_station)]
    pub pending_per_station: Limit,
    /// Operator pairing requests one person may have waiting at once.
    #[schema(title = "Pairing requests per person")]
    #[map(default = UnexPairingLimits::default().pending_per_person)]
    pub pending_per_person: Limit,
    /// Seconds an operator pairing request waits for its Station to answer.
    #[schema(title = "A pairing request waits")]
    #[map(default = UnexPairingLimits::default().wait)]
    pub wait: Seconds,
}

impl Default for UnexPairingLimits {
    fn default() -> Self {
        Self {
            pending_per_station: Limit::at(8),
            pending_per_person: Limit::at(4),
            wait: Seconds::new(30),
        }
    }
}

/// `[secret_prompts]`: the device keys of the people who answer an Agent's request for a secret.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, ToValue, FromValue, Schema)]
#[map(deny_unknown_fields)]
pub struct UnexSecretPromptLimits {
    /// Seconds a device certificate the gateway signs holds, more than 0. Longer is looser: a
    /// stolen device and its certificate answer prompts until it ends or a root revokes it.
    #[schema(title = "A device certificate lasts")]
    #[map(default = UnexSecretPromptLimits::default().device_certificate_lifetime)]
    pub device_certificate_lifetime: Seconds,
    /// Seconds a device has to prove it holds its key after the gateway gave it a nonce, more
    /// than 0. Longer is looser.
    #[schema(title = "A device proof waits")]
    #[map(default = UnexSecretPromptLimits::default().nonce_wait)]
    pub nonce_wait: Seconds,
    /// Nonces one person may hold at once, for devices that are enrolling; at least 1. More is looser.
    #[schema(title = "Device nonces per person")]
    #[map(default = UnexSecretPromptLimits::default().nonces_per_person)]
    pub nonces_per_person: Limit,
    /// Bytes of an answer the gateway takes to a prompt: a schema's worth of ciphertext and the
    /// words round it, at most coqui-acp's `schema_bytes` and room for the envelope. Larger or
    /// `none` is looser.
    #[schema(title = "Largest prompt answer", format = "bytes")]
    #[map(default = UnexSecretPromptLimits::default().message_bytes)]
    pub message_bytes: Limit,
    /// Seconds between the writes that record a claimant's reads of a Run's prompts (their
    /// `seen`), more than 0: a claimant who reads sooner than that leaves the record as it is. It
    /// paces writes and bounds nothing, but a Station counts a claimant as present for its own
    /// `presence` after the last write, so keep this well below that (a quarter of it).
    #[schema(title = "A claimant's read is recorded every")]
    #[map(default = UnexSecretPromptLimits::default().seen_every)]
    pub seen_every: Seconds,
}

impl Default for UnexSecretPromptLimits {
    fn default() -> Self {
        Self {
            device_certificate_lifetime: Seconds::new(8 * 60 * 60),
            nonce_wait: Seconds::new(60),
            nonces_per_person: Limit::at(8),
            message_bytes: Limit::at(80 * KIB),
            seen_every: Seconds::new(15),
        }
    }
}

/// The keys of each table that pace work, not bound it: they are not weakenings.
const PACE: &[&str] = &[
    "poll_wait",
    "page",
    "forget_every",
    "address_window",
    "name_window",
    "attach_token_ttl",
    "write_lease_ttl",
    "input_queue",
    "fanout",
    "hello_timeout",
    "max_wait",
    "recheck_every",
    "frame_slack",
    "socket_buffer_bytes",
    "audit_page",
    "attention_items",
    "attention_history",
    "document_board_wait",
    "station_link_heartbeat",
    "station_link_heartbeat_misses",
    "seen_every",
];

/// One line per bound of `current` looser than its default, its pace keys left out.
fn looser<T: ToValue + Default>(prefix: &str, current: &T) -> Vec<String> {
    let (Some(current), Some(default)) = (
        crate::directorates::m::records::settings_of(current, |key| PACE.contains(&key)),
        crate::directorates::m::records::settings_of(&T::default(), |_| false),
    ) else {
        return Vec::new();
    };
    crate::bounds::looser(prefix, &current, &default, &["station_token_min_bytes"])
}

/// Refuses a zero for each named [`Limit`]: nothing could pass it.
fn at_least_one(prefix: &str, limits: &[(&str, Limit)]) -> Result<(), String> {
    match limits.iter().find(|(_, limit)| limit.get() == Some(0)) {
        Some((key, _)) => Err(format!("{prefix}.{key}: at least 1")),
        None => Ok(()),
    }
}

impl UnexLimits {
    /// Checks what cannot work: a zero where nothing could pass or fit.
    ///
    /// # Errors
    /// Names the first key that is not acceptable.
    pub fn validate(&self) -> Result<(), String> {
        let gateway = &self.gateway;
        at_least_one(
            "gateway",
            &[
                ("runs", gateway.runs),
                ("clients_per_run", gateway.clients_per_run),
                ("scrollback_events", gateway.scrollback_events),
                ("frame_bytes", gateway.frame_bytes),
                ("input_frames_per_second", gateway.input_frames_per_second),
                ("browser_keys_per_sign_in", gateway.browser_keys_per_sign_in),
                ("browser_links", gateway.browser_links),
                ("browser_unproven_links", gateway.browser_unproven_links),
                (
                    "browser_unproven_per_address",
                    gateway.browser_unproven_per_address,
                ),
                (
                    "browser_links_per_sign_in",
                    gateway.browser_links_per_sign_in,
                ),
                ("browser_streams", gateway.browser_streams),
                ("station_links", gateway.station_links),
                ("station_unproven_links", gateway.station_unproven_links),
            ],
        )?;
        for (key, value) in [
            ("input_queue", gateway.input_queue),
            ("fanout", gateway.fanout),
            (
                "station_link_heartbeat_misses",
                u64::from(gateway.station_link_heartbeat_misses),
            ),
        ] {
            if value == 0 {
                return Err(format!("gateway.{key}: at least 1"));
            }
        }
        for (key, value) in [
            ("attach_token_ttl", gateway.attach_token_ttl),
            ("write_lease_ttl", gateway.write_lease_ttl),
            ("access_token_ttl", gateway.access_token_ttl),
            ("browser_proof_wait", gateway.browser_proof_wait),
            ("station_proof_wait", gateway.station_proof_wait),
            ("station_recheck", gateway.station_recheck),
            ("station_link_staleness", gateway.station_link_staleness),
            ("station_link_heartbeat", gateway.station_link_heartbeat),
        ] {
            if value.0.is_zero() {
                return Err(format!("gateway.{key}: more than 0"));
            }
            if std::time::Instant::now().checked_add(value.0).is_none() {
                return Err(format!("gateway.{key}: too long to add to the time"));
            }
        }
        if gateway.station_link_staleness.0 < gateway.station_recheck.0 {
            return Err("gateway.station_link_staleness: at least station_recheck".to_owned());
        }
        // A sign-in naming no lifetime gets `access_token_ttl`, which the bound would refuse.
        if !gateway
            .access_token_max_ttl
            .allows(gateway.access_token_ttl.0)
        {
            return Err("gateway.access_token_ttl: at most access_token_max_ttl".to_owned());
        }
        if self.timeline.page == 0 {
            return Err("timeline.page: at least 1".to_owned());
        }
        if self.timeline.audit_page == 0 {
            return Err("timeline.audit_page: at least 1".to_owned());
        }
        at_least_one("timeline", &[("max_page", self.timeline.max_page)])?;
        if self.search.page == 0 {
            return Err("search.page: at least 1".to_owned());
        }
        at_least_one(
            "search",
            &[
                ("max_page", self.search.max_page),
                ("scan", self.search.scan),
                ("filter_bytes", self.search.filter_bytes),
            ],
        )?;
        at_least_one(
            "attach",
            &[
                ("clients", self.attach.clients),
                ("queue", self.attach.queue),
            ],
        )?;
        // A prompt that fits must fit the socket, escaped.
        let attach = &self.attach;
        let widest = attach
            .prompt_bytes
            .or_max()
            .saturating_mul(6)
            .saturating_add(attach.frame_slack.or_max());
        if attach
            .socket_bytes
            .get()
            .is_some_and(|socket| socket < widest as u64)
        {
            return Err(
                "attach.socket_bytes: at least 6 times prompt_bytes plus frame_slack".to_owned(),
            );
        }
        if self.login.forget_every == 0 {
            return Err("login.forget_every: at least 1".to_owned());
        }
        at_least_one(
            "pairing",
            &[
                ("pending_per_station", self.pairing.pending_per_station),
                ("pending_per_person", self.pairing.pending_per_person),
            ],
        )?;
        if self.pairing.wait.0.is_zero() {
            return Err("pairing.wait: more than 0".to_owned());
        }
        at_least_one(
            "secret_prompts",
            &[
                ("nonces_per_person", self.secret_prompts.nonces_per_person),
                ("message_bytes", self.secret_prompts.message_bytes),
            ],
        )?;
        for (key, value) in [
            (
                "device_certificate_lifetime",
                self.secret_prompts.device_certificate_lifetime,
            ),
            ("nonce_wait", self.secret_prompts.nonce_wait),
            ("seen_every", self.secret_prompts.seen_every),
        ] {
            if value.0.is_zero() {
                return Err(format!("secret_prompts.{key}: more than 0"));
            }
            // A wait the clock cannot add to now would panic where it is used.
            if std::time::Instant::now().checked_add(value.0).is_none()
                || std::time::SystemTime::now().checked_add(value.0).is_none()
            {
                return Err(format!("secret_prompts.{key}: too long to add to the time"));
            }
        }
        Ok(())
    }

    /// One line per bound looser than its default; the keys that pace the gateway are left
    /// out. The Station token's smallest size is looser the smaller it is.
    pub fn weakenings(&self) -> Vec<String> {
        let mut found = looser("unex.gateway", &self.gateway);
        found.extend(looser("unex.controls", &self.controls));
        found.extend(looser("unex.timeline", &self.timeline));
        found.extend(looser("unex.search", &self.search));
        found.extend(looser("unex.attach", &self.attach));
        found.extend(looser("unex.login", &self.login));
        found.extend(looser("unex.text", &self.text));
        found.extend(looser("unex.pairing", &self.pairing));
        found.extend(looser("unex.secret_prompts", &self.secret_prompts));
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::directorates::m::config::UnexRecord;

    #[test]
    fn defaults_have_no_weakening_and_a_looser_bound_is_one() {
        assert!(UnexLimits::default().weakenings().is_empty());
        let mut limits = UnexLimits::default();
        limits.gateway.frame_bytes = Limit::UNBOUNDED;
        limits.gateway.station_token_min_bytes = 8;
        limits.controls.pending_per_station = Limit::at(128);
        limits.controls.poll_wait = Seconds::new(9);
        limits.gateway.session_idle = TimeLimit::secs(7_200);
        limits.gateway.access_token_ttl = Seconds::new(7_200);
        let found = limits.weakenings();
        assert_eq!(found.len(), 5, "{found:?}");
        assert!(
            found
                .iter()
                .any(|line| line.starts_with("unex.gateway.session_idle 7200")),
            "{found:?}"
        );
        assert!(
            found
                .iter()
                .any(|line| line.starts_with("unex.gateway.access_token_ttl 7200")),
            "{found:?}"
        );
        assert!(
            found
                .iter()
                .any(|line| line.starts_with("unex.gateway.frame_bytes none"))
        );
        assert!(
            found
                .iter()
                .any(|line| line.contains("station_token_min_bytes 8"))
        );
        assert!(
            found
                .iter()
                .any(|line| line.contains("pending_per_station 128"))
        );
    }

    #[test]
    fn tables_read_numbers_none_and_refuse_nonsense() {
        let read = crate::directorates::m::records::from_toml::<UnexRecord>;
        let limits = read(
            "[gateway]\nframe_bytes = \"none\"\nattach_token_ttl = 600\n[controls]\npending_per_station = 1\n",
        )
        .unwrap()
        .limits();
        assert_eq!(limits.gateway.frame_bytes, Limit::UNBOUNDED);
        assert_eq!(limits.gateway.attach_token_ttl, Seconds::new(600));
        assert_eq!(limits.controls.pending_per_station, Limit::at(1));
        assert!(limits.validate().is_ok());
        assert!(read("[gateway]\nno_such = 1\n").is_err());
        let mut zero = UnexLimits::default();
        zero.gateway.runs = Limit::at(0);
        assert_eq!(zero.validate(), Err("gateway.runs: at least 1".to_owned()));
        let mut token = UnexLimits::default();
        token.gateway.access_token_ttl = Seconds::new(0);
        assert_eq!(
            token.validate(),
            Err("gateway.access_token_ttl: more than 0".to_owned())
        );
        token.gateway.access_token_ttl = Seconds::new(7_200);
        token.gateway.access_token_max_ttl = TimeLimit::secs(3_600);
        assert_eq!(
            token.validate(),
            Err("gateway.access_token_ttl: at most access_token_max_ttl".to_owned())
        );
        let mut off = UnexLimits::default();
        off.gateway.session_max = TimeLimit::secs(0);
        assert!(off.validate().is_ok(), "no renewal is a choice");
        assert!(off.weakenings().is_empty(), "and a stricter one");
        let table = read("[gateway]\nsession_cookie = false\n")
            .unwrap()
            .limits();
        assert!(!table.gateway.session_cookie);
        assert!(UnexLimits::default().gateway.session_cookie);
        assert!(table.weakenings().is_empty(), "memory alone is stricter");
    }

    #[test]
    fn a_station_link_needs_a_registry_read_within_a_strict_default_that_longer_loosens() {
        let mut limits = UnexLimits::default();
        assert_eq!(
            limits.gateway.station_link_staleness,
            Seconds::new(3),
            "three times the default recheck"
        );
        assert!(limits.weakenings().is_empty());
        limits.gateway.station_link_staleness = Seconds::new(30);
        let weakened = limits.weakenings().join(
            "
",
        );
        assert!(
            weakened.contains("station_link_staleness"),
            "longer is looser: {weakened}"
        );
        assert!(limits.validate().is_ok());
        limits.gateway.station_link_staleness = Seconds::new(0);
        assert_eq!(
            limits.validate(),
            Err("gateway.station_link_staleness: more than 0".to_owned()),
            "0 is refused"
        );
        limits.gateway.station_link_staleness = Seconds::new(1);
        limits.gateway.station_recheck = Seconds::new(5);
        assert_eq!(
            limits.validate(),
            Err("gateway.station_link_staleness: at least station_recheck".to_owned()),
            "a copy that is always older than its refresh serves nothing"
        );
        let mut heartbeat = UnexLimits::default();
        heartbeat.gateway.station_link_heartbeat_misses = 0;
        assert_eq!(
            heartbeat.validate(),
            Err("gateway.station_link_heartbeat_misses: at least 1".to_owned())
        );
    }

    #[test]
    fn pairing_limits_keep_strict_defaults_validate_bounds_and_report_weakenings() {
        let mut limits = UnexLimits::default();
        assert_eq!(limits.pairing.pending_per_station, Limit::at(8));
        assert_eq!(limits.pairing.pending_per_person, Limit::at(4));
        assert_eq!(limits.pairing.wait, Seconds::new(30));
        assert!(limits.weakenings().is_empty());

        limits.pairing.pending_per_station = Limit::at(16);
        limits.pairing.pending_per_person = Limit::at(12);
        let weakened = limits.weakenings().join("\n");
        assert!(
            weakened.contains("unex.pairing.pending_per_station 16"),
            "{weakened}"
        );
        assert!(
            weakened.contains("unex.pairing.pending_per_person 12"),
            "{weakened}"
        );

        let mut zero_station = UnexLimits::default();
        zero_station.pairing.pending_per_station = Limit::at(0);
        assert_eq!(
            zero_station.validate(),
            Err("pairing.pending_per_station: at least 1".to_owned())
        );
        let mut zero_person = UnexLimits::default();
        zero_person.pairing.pending_per_person = Limit::at(0);
        assert_eq!(
            zero_person.validate(),
            Err("pairing.pending_per_person: at least 1".to_owned())
        );
        let mut zero_wait = UnexLimits::default();
        zero_wait.pairing.wait = Seconds::new(0);
        assert_eq!(
            zero_wait.validate(),
            Err("pairing.wait: more than 0".to_owned())
        );
    }

    #[test]
    fn secret_prompt_limits_are_strict_by_default_refuse_zero_and_report_longer_as_looser() {
        let read = crate::directorates::m::records::from_toml::<UnexRecord>;
        let strict = UnexLimits::default();
        assert_eq!(
            strict.secret_prompts.device_certificate_lifetime,
            Seconds::new(28_800)
        );
        assert_eq!(strict.secret_prompts.nonce_wait, Seconds::new(60));
        assert!(strict.weakenings().is_empty());

        let longer =
            read("[secret_prompts]\ndevice_certificate_lifetime = 86400\nnonce_wait = 300\n")
                .unwrap()
                .limits();
        assert!(longer.validate().is_ok());
        let weakened = longer.weakenings().join("\n");
        assert!(
            weakened.contains("unex.secret_prompts.device_certificate_lifetime 86400"),
            "{weakened}"
        );
        assert!(
            weakened.contains("unex.secret_prompts.nonce_wait 300"),
            "{weakened}"
        );
        let shorter = read("[secret_prompts]\ndevice_certificate_lifetime = 600\n")
            .unwrap()
            .limits();
        assert!(shorter.weakenings().is_empty(), "shorter is stricter");
        assert!(read("[secret_prompts]\nno_such = 1\n").is_err());

        let mut none = UnexLimits::default();
        none.secret_prompts.device_certificate_lifetime = Seconds::new(0);
        assert_eq!(
            none.validate(),
            Err("secret_prompts.device_certificate_lifetime: more than 0".to_owned())
        );
        let mut none = UnexLimits::default();
        none.secret_prompts.nonce_wait = Seconds::new(0);
        assert_eq!(
            none.validate(),
            Err("secret_prompts.nonce_wait: more than 0".to_owned())
        );
    }

    #[test]
    fn a_wait_the_clock_cannot_add_to_now_is_refused_where_it_is_set() {
        let huge = Seconds(std::time::Duration::from_secs(u64::MAX));
        let mut nonce = UnexLimits::default();
        nonce.secret_prompts.nonce_wait = huge;
        assert_eq!(
            nonce.validate(),
            Err("secret_prompts.nonce_wait: too long to add to the time".to_owned())
        );
        let mut lifetime = UnexLimits::default();
        lifetime.secret_prompts.device_certificate_lifetime = huge;
        assert_eq!(
            lifetime.validate(),
            Err(
                "secret_prompts.device_certificate_lifetime: too long to add to the time"
                    .to_owned()
            )
        );
        let mut proof = UnexLimits::default();
        proof.gateway.browser_proof_wait = huge;
        assert_eq!(
            proof.validate(),
            Err("gateway.browser_proof_wait: too long to add to the time".to_owned())
        );
        // A long wait the clock can hold is only a looser one.
        let mut long = UnexLimits::default();
        long.secret_prompts.nonce_wait = Seconds::new(86_400);
        assert!(long.validate().is_ok());
    }

    #[test]
    fn device_nonces_per_person_default_to_eight_refuse_zero_and_report_more_as_looser() {
        let read = crate::directorates::m::records::from_toml::<UnexRecord>;
        let strict = UnexLimits::default();
        assert_eq!(strict.secret_prompts.nonces_per_person, Limit::at(8));
        assert!(strict.weakenings().is_empty());
        let more = read("[secret_prompts]\nnonces_per_person = 20\n")
            .unwrap()
            .limits();
        assert!(more.validate().is_ok());
        let weakened = more.weakenings().join("\n");
        assert!(
            weakened.contains("unex.secret_prompts.nonces_per_person 20"),
            "{weakened}"
        );
        let none = read("[secret_prompts]\nnonces_per_person = \"none\"\n")
            .unwrap()
            .limits();
        assert!(!none.weakenings().is_empty(), "no bound is looser");
        let mut zero = UnexLimits::default();
        zero.secret_prompts.nonces_per_person = Limit::at(0);
        assert_eq!(
            zero.validate(),
            Err("secret_prompts.nonces_per_person: at least 1".to_owned())
        );
    }

    #[test]
    fn the_largest_prompt_answer_is_80_kib_zero_is_refused_and_more_is_looser() {
        let read = crate::directorates::m::records::from_toml::<UnexRecord>;
        let strict = UnexLimits::default();
        assert_eq!(strict.secret_prompts.message_bytes, Limit::at(80 * KIB));
        let more = read(
            "[secret_prompts]
message_bytes = 1048576
",
        )
        .unwrap()
        .limits();
        let weakened = more.weakenings().join(
            "
",
        );
        assert!(
            weakened.contains("unex.secret_prompts.message_bytes"),
            "{weakened}"
        );
        let mut zero = UnexLimits::default();
        zero.secret_prompts.message_bytes = Limit::at(0);
        assert_eq!(
            zero.validate(),
            Err("secret_prompts.message_bytes: at least 1".to_owned())
        );
    }
}
