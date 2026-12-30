# ADR-0009: Protection against abuse

- Status: Proposed
- Date: 2026-12-30

## Context

Everyone can create any number of keys, so a program could register thousands of names, or fill the storage. This has happened to other registries: PyPI [suspended new users and projects](https://techradar.com/news/pypl-suspends-new-projects-and-user-sign-ups-following-flood-of-malware) in 2023 because of the number of malicious ones. Limits for each key do not help alone, because the next key is free.

mmmpm has no accounts, and should not depend on GitHub or another service for the identity of authors.

## Decision

### A person confirms each new key once

Before a key registers its first name, its owner opens a page of the registry in the browser and passes [Cloudflare Turnstile](https://developers.cloudflare.com/turnstile/). `mmmpm publish` shows the address and waits. The registry stores only the public key and the time.

- Only registering a name needs a confirmed key. Later releases, yanks, and other keys that the owner adds to a name do not. The same page asks for the agreement to the [policy of the registry](0010-registry-policies.md), which every key needs.
- The operator can confirm a key without the page: `mmmpm-server confirm-key`. The author still has to agree to a policy.
- `mmmpm publish` signs the address of the page, so that nobody can confirm the key of someone else.
- Without the settings for Turnstile, the registry does not need confirmations. This is for private registries and development.

This stops simple programs. It does not show who a person is, or that a package is harmless; for these cases, there is the [removal by the operator](0008-yanking-and-removal.md).

### Limits

| Action | Counted for | At once | Then one more every |
|---|---|---|---|
| Register a name | key | 5 | 10 minutes |
| Change the keys of a name | package | 10 | 10 minutes |
| Publish a release | package | 30 | 1 minute |
| Yank or undo | package | 100 | 1 minute |
| Any request that can change something | network address | 100 | 2 seconds |

The limits for new names, releases and yanks are [those of crates.io](https://github.com/rust-lang/crates.io/blob/main/src/rate_limiter.rs), which counts for each user. We count releases for each package, because its owner can change keys. For IPv6, a /64 network counts as one address.

- All files of a package can have 10 GiB, [as in PyPI](https://docs.pypi.org/project-management/storage-limits/), and those of the registry 100 GiB. The operator can change both. A file that several releases have counts once.
- The server receives at most 8 releases at the same time, one for each package, and two from one network address. It ends an upload that sends nothing for a minute, or that is slower than 1 Mbit/s on average.
- A signed name record or yank statement can have 16 KiB, because everyone who installs a package reads all of its name records.

The counters are in the memory of the server. They start again with it, and would not work for several servers.

### Pause

`mmmpm-server pause` stops new names, releases, and confirmations at once. Installing still works. Owners can still yank and change their keys, because this may be urgent during an attack.

## Alternatives

- **The operator approves each key:** also stops people with bad intentions, but authors have to wait, and it is work for the operator.
- **Login with GitHub or another service:** makes authors depend on that service.
- **Confirmation by email:** the registry would have to store personal data and send mail, and programs can receive mail too.
- **Codes from an authenticator app:** show that the same person returns, but a program can create them.

## Consequences

- An author needs a browser once, on any computer.
- The page loads a script from Cloudflare, which receives the address of the author. Registration does not work while Turnstile is not available.
- Releases that arrive at the same time can exceed the total size slightly, because each is checked before its files arrive.
