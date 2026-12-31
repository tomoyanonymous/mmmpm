# Operations Documentation

- [Run a registry](deployment.md) describes the installation, backups, monitoring and updates.
- [Release of the mmmpm command](release.md) describes how to publish `mmmpm` and its installers.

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
# Accept no new names and releases in the whole registry, for example during an attack
mmmpm-server pause --reason "We are cleaning up spam"
mmmpm-server resume
# Let a key register names without the check in the browser. The author still has to agree to a policy
mmmpm-server confirm-key ed25519:...
```

- `remove` and `reset-owner` ask before they change something. `--yes` answers the question where there is no terminal.
- If `remove` could not delete all files, correct the cause and repeat it. It also names other releases that have the same files, which stay available.
- A removal cannot be undone. If a content delivery network is in front of the storage, delete the files from its cache too.
- Before `reset-owner`, find out by other means than the request that the person is the one who registered the name. Compare the new key with them.

## Policy

Each registry has its own policy, see [ADR-0010](../adr/0010-registry-policies.md). Without the two variables, authors do not have to agree to anything.

| Variable | Meaning |
|---|---|
| `MMMPM_POLICY_FILE` | File with the policy as plain text, which the registry shows at `/policy`. The server reads it when it starts |
| `MMMPM_POLICY_VERSION` | Name of the version, for example a date. If you change it, all authors have to agree again before their next release. Keep it for corrections that do not change the rules |

The file in `policies/` is for registry.mimium.org. Write your own for another registry.

## Protection against abuse

See [ADR-0009](../adr/0009-protection-against-abuse.md). An empty variable counts as not set.

| Variable | Meaning |
|---|---|
| `MMMPM_TURNSTILE_SITE_KEY`, `MMMPM_TURNSTILE_SECRET_KEY` | Keys of a [Turnstile widget](https://developers.cloudflare.com/turnstile/get-started/) for the hostname of the registry. Without them, every key can register names |
| `MMMPM_TRUST_PROXY` | `true` if a proxy in front of the server adds the address of the client to `X-Forwarded-For`. Without it, all requests through the proxy share one limit. Do not set it if clients can reach the server directly |
| `MMMPM_MAX_PACKAGE_TOTAL` | Bytes for all files of a package, 10 GiB by default |
| `MMMPM_MAX_REGISTRY_TOTAL` | Bytes for all files of the registry, 100 GiB by default. Set it below the size of the storage |

- The server uses the last address in `X-Forwarded-For`, so there can be only one proxy.
- Run only one server process. The counters for the limits are in its memory.
- The server sends requests to `challenges.cloudflare.com`, and needs the CA certificates of the system for that.
- `MMMPM_TURNSTILE_VERIFY_URL` replaces the address for checking answers, for tests. Cloudflare has [keys for tests](https://developers.cloudflare.com/turnstile/troubleshooting/testing/), which always succeed or fail.
