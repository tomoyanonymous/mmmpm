# ADR-0010: Policies of registries

- Status: Proposed
- Date: 2026-12-31

## Context

A public registry needs rules, for example about reserved names and about content that nobody may publish. Everyone can run a registry with mmmpm, and its operator decides about the rules. Authors have to know and accept them before they publish.

## Decision

- Each registry has its own policy, or none. The operator provides the text and a version. mmmpm has no rules of its own, and the repository only contains the text of [registry.mimium.org](../../policies/registry.mimium.org.txt).
- The registry shows the text at `/policy`.
- Every key has to agree before it publishes a name or a release. This uses the page on which a person [confirms a new key](0009-protection-against-abuse.md), so that a new author opens only one page.
- The registry stores the key, the version, the time, and the exact text that the author saw.
- If the operator changes the version, authors have to agree again before their next release. For a correction that does not change the rules, the operator keeps the version.
- Yanking and changing keys do not need an agreement, because they may be urgent. Installing does not need one either.

## Alternatives

- **A signature of the author under the policy:** proves that the owner of the key agreed. But the author would have to enter the passphrase for the page, and the client would need to show the text. This can be added later.
- **The text on another website:** the registry could not store to what the authors agreed.
- **A new agreement for every change of the text:** each corrected typing error would stop the publishing of all authors.

## Consequences

- The page does not prove that the owner of the key agreed. Someone else who knows the public key could open it. The owner sees the address when publishing, and the registry can show when the agreement happened.
- Automatic publishing, for example in CI, stops after the version changes, until the author agrees in a browser.
- Keys that an owner adds to a name need their own agreement before they publish releases.
