# ADR-0011: Credits, licenses and artist profiles

- Status: Proposed
- Date: 2026-12-31

## Context

A package can have several authors who do not want a hierarchy among them. An author can also be a group, whose members change over time. Generative models may have written code or made samples, and listeners and other authors may want to know that. A release is signed and never changes, so whatever it contains stays as it was on the day of publishing.

## Decision

### Credits in a release

- `authors` lists names, at least one. The order has no meaning. A group is credited by its name, without its members.
- `authors` gives no rights. The [name record](0005-package-name-ownership.md) decides who can publish.
- `contact_email` is one optional address for the whole package. It is in `mmmpm.toml`, and so in the archive, but not in the metadata of the release.
- `[ai]` declares how the package was made: `code` and `samples` list the models that were used for each. An empty list means none, and a missing field means that the authors do not say. Nobody checks the declaration.
- `license` applies to the whole package. The optional `samples_license` replaces it for the recordings and other samples, because these often have other rights than the code.
- mmmpm does not require any of the statements about AI. The [policy of a registry](0010-registry-policies.md) can recommend or require them.

### Artist profiles (later, not implemented)

This part is a direction for after the first public release, not a finished design.

- A profile in a registry describes an artist, who is a person or a group. It can change at any time, unlike a release.
- A membership connects a person with a group, with a start and an optional end. It counts only after both sides signed it with their keys, so that nobody can claim a member or a group.
- Showing a membership is optional, because some artists do not want to reveal who they are.
- A later version of the metadata can connect a name in `authors` with the identifier of a profile, because different artists can have the same name. Releases without such a connection stay valid.

[MusicBrainz](https://musicbrainz.org/doc/Artist_Credits) separates the credit on a work from the artist in a similar way, and stores memberships as [relationships between artists](https://musicbrainz.org/relationships/artist-artist).

### Wishes about AI training (later, not implemented)

- Authors could say whether they want that others train models with their package, separately for the code, the samples, and the sound that the code renders. The three can have different rights: a sound can carry the composition of a work, but a sound from a general tool usually does not belong to the author of the tool.
- This would be a statement of a wish, not a term of a license. Whether an author can forbid training depends on the law of each country, and people who only have a rendered recording never agreed to anything.

## Alternatives

- **One `author` and a list of co-authors:** forces a hierarchy.
- **`Name <email>` for each author, like Cargo:** puts more personal data into public files than one contact address does.
- **Members of a group in each release:** becomes wrong when the group changes, and cannot be corrected.
- **Forbidding AI training in the policy of a registry:** cannot bind people who did not agree to the policy, and would promise authors a protection that the registry cannot give.
- **Only naming models in `authors`:** does not say what a model was used for, and does not suit authors who do not see a model as an author.

## Consequences

- Programs cannot tell from `authors` alone whether a name is a person, a group, or a model.
- An error in the credits of a release can only be corrected in a new version.
