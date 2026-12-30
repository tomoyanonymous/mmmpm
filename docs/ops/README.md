# Operations Documentation

## Commands for the operator

`mmmpm-server` without arguments runs the registry. The other commands change the registry directly, and need the same environment variables as the server, above all `DATABASE_URL`, `MMMPM_REGISTRY_URL` and `MMMPM_STORAGE`. The server can keep running. See [ADR-0008](../adr/0008-yanking-and-removal.md).

```bash
# Remove a version and its files. The reason is public
mmmpm-server remove my-synth --version 1.0.0 --reason "Contains malware"
# Remove all versions, and block the name
mmmpm-server remove my-synth --reason "Spam"
# Accept nothing new for a name, or accept it again
mmmpm-server block my-synth --reason "Under investigation"
mmmpm-server unblock my-synth
# Give a name to a new owner, who sent the output of `mmmpm key request-reset my-synth`
mmmpm-server reset-owner request.json
```

- `remove` and `reset-owner` ask before they change something. `--yes` answers the question where there is no terminal.
- If `remove` could not delete all files, correct the cause and repeat it. It also names other releases that have the same files, which stay available.
- A removal cannot be undone. If a content delivery network is in front of the storage, delete the files from its cache too.
- Before `reset-owner`, find out by other means than the request that the person is the author. Compare the new key with them.

## Plans

This directory will contain:
- Deployment guides
- Infrastructure setup
- Operational procedures
- Monitoring and maintenance guides
