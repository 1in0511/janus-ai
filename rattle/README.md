# The document readers in Rattle

Janus reads files from anywhere: Word, Excel, PowerPoint, OpenDocument, EPUB, emails, archives and PDFs. This folder builds the code that does it, `src/office` and `src/pdf`, with [Rattle](https://github.com/anthropics/rattle), a language like Rust whose programs can be proved correct.

**Nothing is proved yet.** The build passes `--unproved`, and for such builds Rattle guarantees nothing, not even the memory safety that Rust gives. This is the ground for proofs, not a safer Janus, and the app doesn't use it: `cargo build` neither reads this folder nor needs Rattle, on any platform.

## What is where

- **The readers are the app's own files.** `build.sh` copies `src/office`, `src/pdf`, `src/platform/encoding.rs`, `src/domain/date.rs`, `src/core/lock.rs` and the HTML part of `src/workspace/tools/web.rs`, and Rattle compiles them as they are, so there is no second copy to keep in step. A change to them has to stay within what Rattle's compiler takes.
- **`crates/` has what they use from other crates**, written for Rattle, since it can't build crates.io's: `flate2`, `sha2`, `base64`, `regex`, `url`, `image` and `libc`, each with only what the readers call, and `janus` for the app's lock.
- **`documents/`** is the crate that holds the readers, and **`reader/`** the program `janus-documents`, which prints a document's text.

## Building

You need x86-64 Linux with AVX2, a C compiler, and a checkout of Rattle with its compiler built (`rattle/build/rattle`; see its README). It was last built with Rattle's commit `3237c14`.

```sh
RATTLE=/path/to/rattle/rattle ./build.sh        # build/janus-documents
RATTLE=/path/to/rattle/rattle ./build.sh test   # and every crate's tests, the app's for the readers among them
build/janus-documents report.docx
```

## Where it differs from the app

- **Damaged compressed data**: `flate2` drops what it has inflated since the last whole 32 KiB before the damage. The one here keeps it, so a few damaged PDFs give text that the app doesn't find.
- **Links** to a host name outside ASCII are left out, since `url` has no Punycode.
- **`regex::bytes`** knows only the one pattern that the PDF reader has, and refuses others.
- **Compression** is only there for the tests to make their files. It packs a little differently from `flate2`, so `build.sh` changes the size that two tests expect, from 205 to 189 bytes, in its copy.
- Old encodings and the local time zone come from the C library, which no proof could cover.
