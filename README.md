<p align="center">
  <img src="web/icon.svg" width="120" alt="CNCDrive logo">
</p>

<h1 align="center">CNCDrive</h1>

<p align="center">
  Mill circuit boards, flat parts, 3D shapes and spoilboards on a small GRBL machine, from a web page.<br>
  <strong>Not for commercial use</strong> – see <a href="#licence">Licence</a>.
</p>

![A job running, with the board view and webcam](docs/screenshots/machine.png)

<sub>Screenshots use the built-in simulator and the KiCad <code>pic_programmer</code> demo
board. The webcam picture is a drawing.</sub>

## Why

Milling PCBs has always been a pain, with all the steps involved just to get one board.

It starts innocently: "I'll just knock out a quick PCB." Then you turn the Gerbers into
toolpaths in one program, probe the surface and send the G-code with another, and ferry
files between them like a nervous carrier pigeon. Was that the mirrored one? Where did zero
go? Is that still the V bit in the spindle? Three snapped drills and one very shiny,
entirely uncut board later, ordering from a factory and waiting two weeks starts to look
quick.

CNCDrive puts the whole job on one web page: load the design files, set the blank, probe
it, then isolate, drill and cut out. It won't stop you snapping a drill, but it does cut
down the dog work.

## Four ways to mill

![The first page: PCB, Flat, 3D or Spoilboard](docs/screenshots/home.png)

- **PCB**: Gerber and drill files to an isolated, drilled and cut-out board.
- **Flat**: SVG or DXF layers to cut-outs, pockets, engraving and holes in wood, plastic or metal
  sheet.
- **3D**: an STL or STEP model carved from a block, from above.
- **Spoilboard**: flattens the machine's own wasteboard and puts a grid of holes in it.

## PCB milling

- Probes quickly, lifting only **Lift between points** (1 mm) above the last contact.
  Raise it for a badly warped board.
- Probes every point twice, takes a third reading if the two differ by more than 0.02 mm,
  and warns of points that stand out sharply from their neighbours (swarf, a loose board).
- Loads Gerber copper and outline layers and Excellon drill files, singly or as one `.zip`
  of your KiCad plot folder.
- Isolation, copper clearing, drilling and cutout toolpaths for V bits, drills and end mills,
  cutting in depth steps.
- Generates a board edge with holding tabs when there is no outline layer.
- Probes only the area being cut, and corrects the cuts for an uneven surface.
- Re-mills a selected area a little deeper where isolation did not cut through.
- Double-sided boards with pin holes for flipping, the same size as the spoilboard's holes.

## Flat milling

![Flat milling of the example name plate](docs/screenshots/flat.png)

- Loads an SVG (named layers, top-level groups or colours) or an ASCII DXF (its layers).
- Scales the drawing from its own size and turns it to any angle.
- Gives each layer a cut (outside, inside or on the line, pocket, engrave, drill), a tool,
  a depth, a depth per pass and, for profiles, holding tabs.
- **Wood that is not flat:** zero on the spoilboard, probe the highest point of the plank,
  and cuts right through stop just below the spoilboard surface.
- **Thin metal sheet:** probes a grid with the bit itself and follows the surface.
- Allows for a touch plate on material that does not conduct.

A thickly drawn line can be cut to its inside edge, centre or outside edge.

Try it with [docs/examples/sign.svg](docs/examples/sign.svg). It has been run on the
simulator only, not yet on a real machine.

## 3D milling

![A relief model placed in its block, seen in 3D](docs/screenshots/3d.png)

- Loads an STL (taken as millimetres) or a STEP file, and lets you turn and scale it.
- Takes the size of your block and places the model in it.
- **Checks that the machine can mill it** before making any toolpath: the block, the travel
  in X, Y and Z, and whether each bit is long enough. It also warns of overhangs and shows in
  red the places the bit cannot reach.
- Roughs out in levels with an end mill, then follows the surface with a ball nose or end
  mill from your tool list. For raised lettering it can instead follow the outlines with an
  end mill, from the cleared floor upwards, for clean edges.
- Top side only: the back stays flat, and anything under an overhang is left solid.

Try it with [docs/examples/relief.stl](docs/examples/relief.stl). 3D milling has been tested on a
Genmitsu Prover.

## Spoilboard

![A grid of holes ready to cut, with two bolts marked](docs/screenshots/spoilboard.png)

Two separate modes:

- **New board:** cuts a fresh spoilboard out of a sheet lying on the old one: just the
  outline, held by tabs, and four recessed mounting holes for the T-slots.
- **Mounted board:** a wide cutter skims the board on the machine flat, back and forth. It
  can also, if you select it, drill a grid of holes, with a drill or end mill, as many as fit or a number of
  columns and rows, leaving out any that would hit the mounting screws or other bolts you mark.

It refuses work beyond the machine's travel or deeper than the spoilboard. It has been run on
the simulator only.

## On every job

- Jog, zero, spindle control and job running over USB serial, with a simulator to try it out.
- A job carries on if the web page is closed.
- Lifts clear for bit changes (**Tool change lift**, 20 mm).
- Reconnects after a lost link and offers to restore work zero.
- Saved settings, job profiles, machine profiles (name, travel, bed size) and a list of your
  tools.
- Runs on a PC or a Raspberry Pi next to the machine, with optional webcam view.


**PCB and 3D milling have been tested on a Genmitsu Prover (GRBL). Flat and Spoilboard have run
on the simulator only.** Other GRBL 1.1 machines, such as FoxAlien, use the same protocol and
should work, but have not been tried. The Makera Carvera is not supported; see
[what it would take](docs/carvera.md).

## PCB screenshots

| | |
| --- | --- |
| ![Board tab: blank on the CNC table](docs/screenshots/board.png) **Board** – the blank and design on the table | ![Loaded design files](docs/screenshots/files.png) **Files** – your Gerbers and drill files |
| ![Tool list](docs/screenshots/tools.png) **Tools** – your bits and job settings | ![Probed heightmap over the board](docs/screenshots/probe.png) **Probe** – the measured surface |
| ![Toolpaths and warnings](docs/screenshots/paths.png) **Paths** – generated toolpaths | ![Probed surface in 3D](docs/screenshots/surface.png) **Surface 3D** |
| ![A real board being isolated](docs/screenshots/milling.png) **Milling** – a real board being isolated | |

## Getting started

```sh
cargo run --release          # then open http://127.0.0.1:8087/
```

Options:

| Option | Meaning |
| --- | --- |
| `--port 8087` | port to serve on |
| `--sim-speed 20` | how much faster than real time the simulator runs |
| `--listen ADDRESS` | let other computers connect (needs `--password-file`) |
| `--password-file FILE` | web password |
| `--data-dir DIR` | where settings and tools are kept |

Building needs a current stable Rust. Building on Linux needs `libudev-dev`. To use a USB port your user needs to be in the
`dialout` group.

## Running on a Linux PC

Download `cncdrive-<version>-linux-x86_64.tar.gz` from the
[releases page](https://github.com/RichardPar/CNCDrive_PCB/releases). It needs no extra
libraries.

```sh
tar xzf cncdrive-*-linux-x86_64.tar.gz
cd cncdrive-*-linux-x86_64
./cncdrive            # then open http://127.0.0.1:8087/
```

To use the CNC, your user needs to be in the `dialout` group
(`sudo usermod -aG dialout $USER`, then log in again). Some distributions call it `uucp`.
Press Ctrl-C to stop.

To run it as a service that other computers can reach, use `sudo ./install.sh` instead. It
works as on an ARM board, described below and needs systemd and port 80 to be free.

## Running on Windows

**The Windows version is provided for convenience. It is not tested.**

Download `cncdrive-<version>-windows-x86_64.zip`
from the [releases page](https://github.com/RichardPar/CNCDrive_PCB/releases) and unzip it.

Open a Command Prompt in that folder, run `cncdrive.exe`, open `http://127.0.0.1:8087/`, and stop it with
Ctrl-C rather than by closing the window. The machine appears as a `COM` port, and may need the CH340 USB driver. Settings are
kept in `%APPDATA%\cncdrive`.

A webcam is shown if one is found. This has not yet been tried on a Windows machine. Windows must allow it under **Settings → Privacy → Camera**, for desktop apps. The
**N** editions of Windows need Microsoft's Media Feature Pack, without which the program will
not start.

## Running on an ARM board

A small 64-bit ARM Linux board next to the machine, such as a Raspberry Pi, runs CNCDrive,
and you use it from any browser on your network.

**You need:** a board running **64-bit** Linux with systemd (tried on a Raspberry Pi 3B with
Raspberry Pi OS Lite), a network connection, and a USB cable to the CNC. A USB webcam is
optional. 32-bit systems are not covered by this download.

### Install a release

Download `cncdrive-<version>-linux-arm64.tar.gz` from the
[releases page](https://github.com/RichardPar/CNCDrive_PCB/releases) onto the board, then:

```sh
tar xzf cncdrive-*-linux-arm64.tar.gz
cd cncdrive-*-linux-arm64
sudo ./install.sh
```

The installer asks for a web password, then starts CNCDrive as a service that comes back
after every reboot. Open `http://<board-name>.local/`; any user name will do.

To **update**, do the same with a newer release. Your settings are kept. Updating restarts
the program, so never do it while a job is running.

### Looking after it

```sh
systemctl status cncdrive            # is it running?
journalctl -u cncdrive -f            # watch its messages
sudo systemctl restart cncdrive      # restart it
sudo systemctl disable --now cncdrive   # stop it and keep it from starting
```

- Settings, tools and the saved position are in `/var/lib/cncdrive/`.
- The web password is in `/etc/cncdrive/password`. Delete it and run `install.sh` again to
  choose a new one.
- It uses port 80, so no other web server can run on the same board.
- The connection is plain HTTP: keep it on a network you trust, never on the internet.
- If the CNC is not listed in the right-hand column, check the cable and press **Rescan USB**.

### Build it yourself

From a checkout on a Linux PC:

```sh
deploy/build-pi.sh      # static 64-bit binary
deploy/make-card.sh     # Raspberry Pi only: writes Raspberry Pi OS Lite + the app to /dev/mmcblk0 (erases it)
deploy/update.sh user@pi-address   # later: push a new build to the Pi
deploy/package.sh       # make the release archive in dist/ (add x86_64 or windows)
```

`make-card.sh` expects the OS image in `~/Downloads/cncdrive-pi/`. A card made this way
answers at `http://cnc.local/`, and SSH accepts the login password you set while writing
it, or your key.

## Using it

**[User manual](docs/manual.md)** ([PDF](docs/manual.pdf)): all four modes, bit changes, and
what to do when something goes wrong.

In short, for a board: set up the **Board**, load the **Files**, pick the **Tools**,
**Probe** the surface, generate the **Paths**, then run each job under **Milling**. For a
flat part: set the **Stock**, load the **Design**, say what each of the **Layers** does,
generate the **Paths** and run them under **Milling**. For 3D: the **Block**, the **Model**,
the **Cutting** bits, check and generate the **Paths**, then **Milling**. For a spoilboard:
either **New board** then **Milling**, or **Mounted board**: **Surface**, **Grid** and
**Cutter** if you select the holes, then **Milling**.

## Safety

- Tested on a Genmitsu Prover. On any machine, for the first run remove the bit (or zero Z
  well above the board), keep a hand on the power switch, and check jog directions.
- Closing the web page does **not** stop a job. Use STOP or the power switch.
- STOP (or Esc) does a feed hold then a soft reset. It is not an emergency stop: it
  relies on the computer and USB link.
- Drilling and cutout go through the board: use a sacrificial layer.
- By default the server listens on 127.0.0.1 only. `--listen` requires `--password-file`.
  Requests from other origins are refused.

## Limits

- Gerber aperture blocks (`%AB`) and aperture transforms (`%LM/LR/LS`) are rejected.
- Routed arcs in drill files are not supported.
- Without pin holes there is no alignment between the two sides.
- Flat: text, pictures and clones in an SVG are skipped (convert text to paths); clipping
  and masks are ignored; one drawing at a time.
- 3D: from the top only; no holding tabs, so cut the part from the block by hand.
  A STEP file using shapes the reader does not know is refused: export STL instead.
- Flat on wood: pockets and engraving are measured from the highest point, so low spots are
  cut shallower.
- Flat: **Drill circles** with an end mill leaves a loose core in circles over twice its width.
- Loaded files, models and the heightmap last as long as the server runs (the heightmap can be
  exported).

## Layout

| Path | Contents |
| --- | --- |
| `src/gerber.rs`, `src/excellon.rs` | file parsers |
| `src/geom.rs` | polygon union and offsetting |
| `src/project.rs` | settings, placement, auto-cutout |
| `src/cam.rs` | isolation, clearing, drilling, cutout |
| `src/flat/` | SVG import and flat toolpaths |
| `src/solid/` | STL and STEP models, 3D checks and toolpaths |
| `src/spoil.rs` | spoilboard: new board, surfacing, hole grid |
| `src/gcode.rs`, `src/heightmap.rs` | G-code and surface compensation |
| `src/machine/` | GRBL controller, simulator, USB serial, saved position |
| `src/store.rs`, `src/camera.rs` | settings and tools, webcam |
| `deploy/` | Raspberry Pi build, card and update scripts |
| `src/server.rs`, `web/` | HTTP API and the page |

`cargo test` runs the tests.

The **About** link in the top bar shows the version, licence and credits.

## Licence

**Not for commercial use.** CNCDrive is licensed under the
[CNCDrive Noncommercial License 1.0](LICENSE.md). It comes without any warranty. The
libraries it uses keep [their own licences](THIRD-PARTY.md).

Government bodies count as commercial users. Commercial licences are available on request
from the author.
