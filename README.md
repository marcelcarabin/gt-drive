# GTI Drive

A browser driving game written in Rust with the Bevy engine. You cruise a black Golf 6 GTI (a code-built 3D model) around Moșnița Veche, a village near Timișoara, Romania, on a map generated from OpenStreetMap data. It runs as WebAssembly on WebGL2, on desktop and on phones and tablets.

## Features

- Driving model for a front-wheel-drive 2.0 turbo car with a six-speed gearbox; automatic by default, manual shifting with `T`.
- Handbrake turns, tyre skid marks, exhaust flame pops, engine, turbo, tyre, road and crash sounds.
- Map of the area (roads, buildings, water, land, trees) built at tool time from OpenStreetMap into `assets/map.bin`.
- Moving traffic that follows the roads, pedestrians and cyclists on the foot and cycle network.
- Two real shops modelled as 3D buildings, plus street furniture such as utility poles, fences and gardens.
- Time trial: drive through glowing gates in order; the best lap is kept.
- Day/night switch, rain, minimap with zoom, full-screen map, numbered landmarks to jump to, saved home spot.
- Garage: paint colour and finish, rim colour, window tint, neon underglow, engine and grip tuning.
- Settings panel for optional realism (traffic, solid trees and poles, tyre squeal, tyre-limited brakes).
- On-screen touch controls on phones and tablets, with a lighter map and render path (`src/touch.rs`).

## Controls

| Key | Action |
| --- | --- |
| `W` / `Enter` | Start the engine (`Enter` stops it) |
| `W` / `S` | Gas / brake |
| `A` / `D` | Steer |
| `Space` | Handbrake |
| `T`, `Q` / `E` | Manual gearbox on/off, shift down/up |
| `C` | Change camera |
| `V` | Look back |
| Mouse drag | Look around |
| `M` | Big map (click to drive there) |
| `[` / `]` | Minimap zoom |
| `1`-`9` | Jump to a landmark |
| `0` | Jump to the home spot |
| `G` | Save the current spot as home |
| `R` | Put the car back on the road |
| `B` | Time trial on/off |
| `K` | Garage |
| `L` | Day / night |
| `J` | Rain |
| `N` | Mute |
| `F` | Full screen |
| `O` | Settings |
| `H` | Help overlay |

The list comes from the in-game help text in `src/main.rs`.

## Build and run

Requirements: a Rust toolchain with the `wasm32-unknown-unknown` target, and [Trunk](https://trunkrs.dev/).

```sh
rustup target add wasm32-unknown-unknown
cargo install trunk

# Development server at http://127.0.0.1:8080 (no auto-reload; refresh by hand after a rebuild)
trunk serve --cargo-profile web-dev

# Release build into dist/ (fat LTO, wasm-opt -Oz)
trunk build --release
```

Notes:

- `.cargo/config.toml` is git-ignored (per-machine cargo settings). To cache builds, install [sccache](https://github.com/mozilla/sccache) and set `rustc-wrapper = "sccache"` under `[build]` there or in `~/.cargo/config.toml`.
- The optional cargo feature `home` enables a local-only module (`src/home.rs`, not in the repository). Without it the game builds and runs as described here.
- `Cargo.toml` patches `cpal` to `vendor/cpal`, a copy of cpal 0.17.3 with a deeper WebAudio queue so the engine sound does not crackle on slow frames.
- `index.html` copies `assets/local` into the build. That directory is git-ignored and may be empty; the game falls back to its code-built car.

### Regenerating the map

`assets/map.bin` is prebuilt and committed; you only need this to change the map. To rebuild it, put the OpenStreetMap extracts (`buildings.json`, `land.json`, `pois.json`, `roads.json`, `water.json`) in `data/osm/` and run:

```sh
python3 tools/osm2map.py
```

### Packaging

- `python3 tools/pack_itch.py <dist-dir>` prepares a Trunk build for itch.io: removes `assets/local` and splash renders and sets the page to use the code-built car.
- `tools/pack_artifact.py` packs a build as an artifact.
- `build.sh` is a leftover native macOS bundle script (`cargo build --release`, installs `~/Applications/GTI Drive.app`); the project targets the web.

## Project layout

| Path | Contents |
| --- | --- |
| `src/main.rs` | App setup, HUD, minimap, big map, key handling, help text |
| `src/car.rs`, `src/model.rs` | Driving model; code-built car model |
| `src/map.rs`, `src/world.rs`, `src/props.rs`, `src/shops.rs` | Map loading and 3D world: terrain, roads, buildings, street furniture, shops |
| `src/traffic.rs`, `src/npc.rs` | Traffic, pedestrians, cyclists |
| `src/game.rs` | Time trial |
| `src/garage.rs`, `src/garage/` | Car customisation |
| `src/settings.rs`, `src/daynight.rs`, `src/weather.rs`, `src/fx.rs`, `src/sound.rs` | Settings, day/night, rain, skid marks and flames, audio |
| `src/touch.rs`, `src/perf.rs` | Touch input, WebGL2 render-side fixes |
| `index.html` | Trunk entry page, loading screen, touch controls |
| `assets/` | `map.bin`, font, icon |
| `tools/` | Map generator, packaging scripts, fps scripts |
| `vendor/cpal/` | Patched cpal |

## Data and credits

- Map data © OpenStreetMap contributors, available under the [Open Database License (ODbL)](https://www.openstreetmap.org/copyright). `assets/map.bin` is derived from it.
- Font: Alegreya Sans © The Alegreya Sans Project Authors, SIL Open Font License 1.1 (`assets/OFL.txt`).
- `vendor/cpal` is cpal, under its own license (`vendor/cpal/LICENSE`).
- Built with [Bevy](https://bevyengine.org/) 0.20.

## License

The code is released under the [MIT License](LICENSE). Map data is © OpenStreetMap contributors (ODbL); the font and `vendor/cpal` keep their own licenses, see above.
