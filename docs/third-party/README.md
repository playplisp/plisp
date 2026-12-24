# Third-party licence texts

Licence texts of Rust crates that our binaries link and whose published package has no usable text
(empty, only a link, or missing). `tools/third_party_licences.py` writes the notices file for the
firmware, the `plisp` command (every release target) and the npm package. It takes the text from the
package, else from here, and **fails** when a crate has neither. A file counts as a text only if it
carries the licence's own words (not a link, not empty, not source code).

Where each text came from is the first line of its file. Order tried: the commit the package was built
from (`.cargo_vcs_info.json`), then the release tag, then the default branch (the file says so).

Crates with a special source:

- `rp-pac`, `rp2040-boot2` (BSD-3-Clause, Raspberry Pi): their repositories have no licence file. The
  text is the one in `raspberrypi/pico-sdk` 2.1.1; the copyright lines are in the crates' own sources.
- `void` (MIT): the package has no commit id and the repository has no tag. Text from the default branch.
- `dispatch` (MIT) has no licence file anywhere. The file is the standard MIT text with the author's name
  from `Cargo.toml`, and says so.
- `sha2-const-stable` (MIT OR Apache-2.0): the package's `LICENSE.md` is empty and its repository is gone.
  Same treatment as `dispatch`, and the file says so.
- `parse_int`: its README says binary form needs no attribution or licence text (CC0 and BSL-1.0 are among
  its licences). The file is that README section, unchanged.

Refresh: `python3 tools/third_party_licences.py --preset <firmware|plisp-cli|plisp-wasm> [--target T] fetch`
(needs network), then the same with `check`. The gate runs `check` for the firmware, the npm package and
all six `plisp` command targets.
