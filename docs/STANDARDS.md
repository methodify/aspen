# Standards: the format

A standard is a technical pattern that a new project starts from: the
approach, the reason for it, and the real files to start with. This page says
how one is written down, so that you can read or make one without Aspen.

Aspen reads the format with `aspen_wire::standard`. To learn how a node keeps
standards, publishes them, and records which project uses which, see
[LIBRARIES.md](LIBRARIES.md).

## A standard is a folder

```
easy-auth/
  SKILL.md
  files/
    easy-auth.bicep
    scripts/check.sh
```

The folder has a `SKILL.md`. Everything else is up to you. By custom, the files
that a project starts from are in `files/`.

Each standard is also a valid [Agent Skill](https://agentskills.io/specification),
so a tool that reads skills can read a standard.

## The header

`SKILL.md` starts with a header:

```yaml
---
name: easy-auth
description: "Deciding where tokens are checked: at the ingress, or in the application."
metadata:
  aspen-standard: "1"
  aspen-goes-with: "sign-in, local-stack"
---
```

| Field | Holds |
|---|---|
| `name` | The standard's id in its library, and the folder's name: lowercase letters, digits, and single hyphens, 64 at most |
| `description` | One line on when a project needs this, 300 characters at most |
| `metadata.aspen-standard` | The version of this format, `"1"`. Without it, a folder is read as format 1 |
| `metadata.aspen-goes-with` | The standards of the same library that this one needs or assumes, with commas between them |

`license`, `compatibility`, and `allowed-tools` are allowed, as in any skill. Put
your own fields under `metadata`. Names that start with `aspen-` are Aspen's, and
one that this page doesn't list is refused.

The header is YAML, and Aspen reads a small part of it: one `field: value` on each
line. When a value holds a colon and a space, starts with something other than a
letter, or is a word like `yes`, put it in double quotes. Aspen says which line to
change.

**When the format is newer:** Aspen refuses a folder whose `aspen-standard` is
higher than the one it knows, and says to update.

## The parts

Write the parts that help, as `##` headings, and leave out the others. Only one is
required: **What we do** or **How**.

| Part | Holds |
|---|---|
| What we do | The approach, stated plainly enough to build from |
| Why | The problem it solves, what was decided against, and what went wrong before |
| How | The steps and settings that matter, and the mistakes that cost time. In a short standard, this and **What we do** can be one part |
| Files | What each file is, and what a new project has to change in it |
| Placeholders | Each placeholder in the files and what it stands for, never the value it replaced |
| What a project decides for itself | Choices with no single right answer, and the question to ask for each one |
| Where it differs | How projects have done it another way, and why |
| Goes with | What the standards in `aspen-goes-with` are to this one |
| Seen in | The repository, commit, and paths it was taken from |

Keep **Where it differs** and **What a project decides for itself** apart. The first
is what happened, and the second is a choice that the next project has to make.

Leave out what a capable model does without being told.

When a standard has no **Why**, no **Seen in**, or a file that the text doesn't
mention, Aspen says so before you publish it. It refuses nothing for that.

## The files

- A folder holds at most 100 files and 2 MB, and `SKILL.md` at most 64 KB.
- A path has printable ASCII characters, 200 at most, with `/` between its parts. It
  can't leave the folder or use a name or a character that Windows doesn't allow. Two
  paths can't differ only in capitals.
- Links and Git folders aren't part of a standard.
- Files are kept byte for byte. Line endings don't change.
- A file that starts with `#!` is executable where it's written out, because not every
  system can store that mark.

## The hash

A standard's hash covers every path and every byte, and it's the same on every system.
It's the SHA-256 of these bytes:

1. `aspen-standard-v1`, then a zero byte.
2. For each file, in the byte order of the paths: the file's SHA-256 in lowercase hex,
   two spaces, the path, and a newline.

Write it as `sha256:` and 64 hex digits. With GNU tools, this gives the same digits:

```
cd easy-auth
{ printf 'aspen-standard-v1\0'
  find . -type f | sed 's|^\./||' | LC_ALL=C sort | tr '\n' '\0' | xargs -0 sha256sum
} | sha256sum
```

`crates/aspen-wire/tests/standards.json` has folders with their hashes.

## What isn't in the folder

A library keeps these beside a standard, because each can change while the text
doesn't, and that mustn't look like a new version to the projects that use it:

- the version number, who published it, and the note on what changed
- whether anyone has built it, or only copied it
- where each file came from, and what was changed in it

## Check a folder

```
cargo run -p aspen-wire --example standard_check -- path/to/easy-auth
```

It prints the hash and what's worth a look, or every reason the folder is refused.
