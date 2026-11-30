<p align="center">
  <img src="crates/deepnest-gui/assets/icon.png" width="96" height="96" alt="deepnest-rust" />
</p>

<h1 align="center">deepnest-rust</h1>

<p align="center">
  <strong>Free, open-source nesting software for laser, plasma, waterjet and CNC cutting, written in Rust.</strong><br />
  An unofficial port of Deepnest. Use the desktop app, or script it from the command line.
</p>

<p align="center">
  <a href="#download">Download</a> ·
  <a href="#build-and-run">Build and run</a> ·
  <a href="#features">Features</a> ·
  <a href="#how-it-works">How it works</a> ·
  <a href="#credits">Credits</a> ·
  <a href="https://github.com/streetgt/deepnest-rust/issues">Issues</a>
</p>

<p align="center">
  <a href="https://github.com/streetgt/deepnest-rust/stargazers"><img src="https://img.shields.io/github/stars/streetgt/deepnest-rust?style=flat" alt="Stars" /></a>
  <a href="#license"><img src="https://img.shields.io/badge/license-GPL--3.0--or--later-blue" alt="Licence" /></a>
  <img src="https://img.shields.io/badge/status-early-orange" alt="Status: early" />
</p>

> **Status:** early and under active development. Expect rough edges.

Deepnest was created by Jack Qiao: [Jack000/Deepnest](https://github.com/Jack000/Deepnest).
This port is based on its maintained continuation,
[deepnest-next/deepnest](https://github.com/deepnest-next/deepnest).

> This is an independent project. It is not affiliated with or endorsed by Jack Qiao or the
> deepnest-next maintainers. For the official apps, follow the links above.

It arranges your parts on sheet material so that as little as possible ends up as scrap:
load SVG or DXF drawings, set the sheet size, start the nest, and export a cut-ready layout.

The original is an Electron app with a JavaScript engine and a C++ add-on. This version is
Rust all the way down: one native executable, no web view, no Node, no C++ toolchain.

## Download

<a href="https://github.com/streetgt/deepnest-rust/releases/latest"><img src="https://img.shields.io/github/v/release/streetgt/deepnest-rust?label=latest%20release" alt="Latest release" /></a>

Get the Windows portable build from the
**[latest release](https://github.com/streetgt/deepnest-rust/releases/latest)**: download
`deepnest-rust-vX.Y.Z-windows-x64-portable.zip`, unzip it anywhere and double-click
`deepnest.exe`. Nothing needs to be installed. It runs on 64-bit Windows 10 and 11.

The zip also contains `deepnest-cli.exe` for the command line and two sample drawings.

**macOS:** there is no ready-made build yet. If you would like one for your MacBook,
[open an issue](https://github.com/streetgt/deepnest-rust/issues) to request it and it can
be added. Until then, on macOS and Linux you can build from source as described below.

## What is here

| Crate | What it is |
|---|---|
| `crates/deepnest-core` | The nesting engine as a library: geometry, no-fit polygons, placement, genetic algorithm |
| `crates/deepnest-io` | SVG and DXF import, SVG / DXF / JSON export |
| `crates/deepnest-gui` | The desktop app (`deepnest`), built with [egui](https://github.com/emilk/egui) |
| `crates/deepnest-cli` | A command line tool (`deepnest-cli`) for scripted nesting |

## Build and run

You need a [Rust toolchain](https://rustup.rs) (1.95 or newer). Nothing else.

```bash
cargo run --release -p deepnest-gui            # the desktop app
cargo run --release -p deepnest-cli -- --help  # the command line tool
cargo test --workspace                         # the test suite
```

The binaries end up in `target/release/` as `deepnest` and `deepnest-cli`.

The portable Windows zip is built by the **Windows portable build** workflow: run it by hand
from the Actions tab to get the zip as an artifact, or push a tag such as `v0.1.0` to publish
it as a release. The tag has to match the version in `Cargo.toml`, which is the number the
app shows.

### Desktop app

1. **Import** parts (SVG or DXF), or drop files on the window. Every closed outline becomes a part.
2. Set the **quantity** of each part. **Mirror** flips a part left to right, for
   drawings made from the other side. Mirror a **sheet** and everything nested on it comes
   out mirrored too, as if the finished sheet had been turned over. The two do not mix: a
   sheet can only be mirrored while no single part is, and the app asks before it does. Tick **Sheet** on an outline to use it as material, or
   use **Add sheet** for a rectangular one.
3. Press **Start nest**. The layout keeps improving until you press **Stop**.
4. **Export** as SVG, DXF or JSON. All sheets go into one file, or tick **One file per
   sheet** in the settings to get `nest-1.svg`, `nest-2.svg`, …

Files, sheets (in mm) and an immediate start can also be given on the command line:

```bash
deepnest assets/henny-penny.svg --sheet 185x110:2 --start
```

### Command line

```bash
deepnest-cli assets/henny-penny.svg --quantity 2 --sheet 185x110mm:3 \
    --generations 10 --output nest.svg --output nest.dxf
```

```
nesting 54 part(s) on up to 3 sheet(s)
  generation   1: 54/54 placed, 2 sheet(s), 18.8% used  [1.0s]
placed:       54 of 54
sheets used:  2
```

Add `--mirror` to flip all parts left to right before nesting, and `--split-sheets` to write one file per sheet (`nest-1.svg`, `nest-2.svg`, ...).
`--help` lists all options (spacing, rotations, placement type, time limit, seed, ...).

### As a library

```rust
use deepnest_core::{Config, PartInput, Polygon, nest};

let parts = vec![
    PartInput { polygon: Polygon::rect(0.0, 0.0, 100.0, 100.0), quantity: 1, is_sheet: true },
    PartInput { polygon: Polygon::rect(0.0, 0.0, 50.0, 50.0), quantity: 4, is_sheet: false },
];
let result = nest(&parts, Config::default(), 1).unwrap();
assert_eq!(result.placed, 4);
```

For a search that runs until you stop it, drive `deepnest_core::Nester::step` yourself.

## Features

- **True-shape nesting**: parts are packed by their real outline, not their bounding box.
  Small parts go into the holes of bigger ones.
- **Keeps improving**: a genetic algorithm searches over insertion order and rotation;
  all CPU cores evaluate layouts in parallel.
- **Three optimization modes**: *Gravity* (narrow nest, usable leftover strip),
  *Bounding box* and *Squeeze* (convex hull).
- **Part rotations**, **spacing** between parts, **quantities** (also from file names such
  as `2x bracket.svg`, `bracket x2.svg` or `bracket.5.svg`), **multiple sheets**, **irregular sheets** and sheets with holes.
- **Common-line awareness**: layouts in which neighbours share cut lines score better.
- **Exact fits**: two 500 x 1000 parts fill a 1000 x 1000 sheet.
- **Curves survive**: nesting works on polygons, but SVG export writes the original
  Bezier curves back, only moved and rotated.
- **Native DXF import** (lines, arcs, circles, ellipses, polylines with bulges, splines,
  block inserts); loose segments are joined into outlines. No conversion service needed.
- mm or inch, light and dark mode, reproducible results from a seed.

## How it works

1. **Import.** Paths are flattened to polygons within the curve tolerance. Outlines are
   sorted into a containment tree: top level outlines are parts, outlines inside them are
   holes, outlines inside holes are parts again.
2. **Prepare.** Parts are grown (and sheets shrunk) by half the spacing and their vertex
   count is reduced, always erring on the side that cannot cause an overlap.
3. **No-fit polygons.** For each pair of parts and rotations, the NFP says where one may
   not be placed relative to the other. It is the Minkowski sum of one outline with the
   mirrored other, computed with [iOverlay](https://github.com/iShape-Rust/iOverlay) as a
   union of edge-pair parallelograms. The same construction gives the inner-fit region of
   a part in a sheet or in another part's hole. NFPs are cached and shared by all threads.
4. **Placement.** Parts are put down one at a time. The free region is the inner-fit
   region minus the NFPs of everything already placed; among its vertices, the one with
   the best score for the chosen optimization mode wins.
5. **Search.** A genetic algorithm mutates and recombines insertion orders and rotations.
   Fitness counts sheets used, the extent of the nest, shared cut lines, and (heavily)
   parts that did not fit.

## Differences from the original

Not ported:

- EPS / PS / DWG import (the original sends these to an online conversion service)
- PLT / HPGL export
- Named presets (settings are simply remembered between sessions)
- Removing the duplicate of a shared cut line on export; common lines only influence the
  score of a layout
- SVG text and images inside parts

Behaves differently:

- SVG files are parsed with [usvg](https://github.com/linebender/resvg), so transforms,
  `<use>`, CSS and real-world units are handled by a full SVG implementation. Lengths are
  kept at 96 units per inch internally.
- DXF is read and written natively. Export uses R12 polylines; curves are flattened to
  0.005 mm.
- Exact fits are supported on rectangular sheets and in rectangular holes. On irregular
  sheets a part needs a hair of clearance.

## Credits

- [Deepnest](https://github.com/Jack000/Deepnest) by Jack Qiao, the original project, and
  [SVGnest](https://github.com/Jack000/SVGnest), where its nesting approach comes from.
- [deepnest-next/deepnest](https://github.com/deepnest-next/deepnest), the community
  continuation this port was written against, and the source of the sample drawings.
- [iOverlay](https://github.com/iShape-Rust/iOverlay) (polygon booleans),
  [usvg](https://github.com/linebender/resvg) (SVG parsing),
  [dxf-rs](https://github.com/ixmilia/dxf-rs) (DXF parsing) and
  [egui](https://github.com/emilk/egui) (user interface).

## License

[GPL-3.0-or-later](LICENSE). See [NOTICE](NOTICE) for attribution.

deepnest-rust is based on Deepnest, which is published under the MIT licence (reproduced
in [LICENSE-MIT-upstream](LICENSE-MIT-upstream)). Deepnest's `LICENSES.md` also lists its
`main/deepnest.js` as GPLv3. This port contains no Deepnest source code, but it follows
that file's design, so it is released under the GPL to comply under either reading.

The sample drawings in `assets/` come from Deepnest's test suite.
