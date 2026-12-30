# Usage policy of the public registry

Draft. It applies when the public registry opens. Other registries that run mmmpm can have their own policy. The rules for names and removals follow those of [crates.io](https://crates.io/policies).

## Names

- The first author who publishes a name owns it.
- Do not reserve names. A package needs something that others can use, or visible work towards it. Do not buy or sell names.
- If you want a name that someone else has, ask its owner. The operator does not give away the name of a package that is in use, even if nobody develops it any more.
- The operator can remove a package that only reserves a name, and give the name to someone who wants to use it. The operator first tries to contact the author, and waits 30 days for an answer. In a case of mass registration, there is no notice.
- If you lost all of your keys, the operator can register a new key for your name, if you can show that you are the author.

## Permanent versions

A published version stays available, so that the projects that use it keep working. If it has a serious bug, [withdraw it](../README.md#withdraw-a-version). Ask the operator to remove a version if it contains something that must not be public, such as private data or a file that you may not distribute. Change a password or key that you published by mistake at once, because others may have copied it.

## What you must not publish

- Programs that harm users, such as malware, or that hide what they do.
- Content that violates the law, or the rights of others. This includes samples and recordings that you may not distribute.
- Packages that pretend to come from someone else, or that use a similar name to deceive.
- Harassment, threats, and private data of others.
- Spam, and files that have nothing to do with a package for mimium.

Do not try to get around the [limits of the registry](adr/0009-protection-against-abuse.md).

## Enforcement

The operator does not check packages before they are published. A package in the registry is not a recommendation. Look at the code of a package and find out who its author is before you allow a [native plugin](../README.md#native-plugins), which can do everything that you can do on your computer.

The operator can remove versions and packages that violate this policy, and block names. The reason is public. In cases without urgency, the author is asked first.

## Report a problem

To be decided before the registry opens: the address for reports about packages, for security problems, and for requests about names and lost keys.
