# agentic-host-child

A program started on this machine as a `host_exec` process or a `host_terminal` session, for the providers that drive a
command-line client: `agentic-host-adb`, `agentic-host-container` and `agentic-host-wsl`.

- `Child::spawn` starts the program with its three pipes, in a tree of its own (a process group with a guardian on
  Unix, a Job Object on Windows) that is ended whole by `kill` and, unless told otherwise, when the host dies.
- Each output stream is read by a thread into a bounded queue, so a program that prints faster than it is read waits;
  nothing buffers without bound (`Pump`).
- `posix::Invocation` reads an `ExecStart` for a POSIX target: a working directory, the last change of each variable,
  a script as `shell -c script`, the program behind `env` when the environment must change.
- `capture` runs a short program to its end for the questions a provider asks its client.

See `AGENTS.md` for the API.
