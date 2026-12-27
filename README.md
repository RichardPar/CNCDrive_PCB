<p align="center">
  <img src="web/icon.svg" width="120" alt="CNCDrive logo">
</p>

<h1 align="center">CNCDrive</h1>

<p align="center">
  Mill printed circuit boards on a small GRBL machine, from a web page.<br>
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

## Features

- Probes quickly, lifting only **Lift between points** (1 mm) above the last contact.
  Raise it for a badly warped board.
- Loads Gerber copper and outline layers and Excellon drill files, singly or as one `.zip`
  of your KiCad plot folder.
- Isolation, copper clearing, drilling and cutout toolpaths for V bits, drills and end mills,
  cutting in depth steps.
- Generates a board edge with holding tabs when there is no outline layer.
- Probes the work area and corrects the cuts for an uneven surface.
- Double-sided boards with pin holes for flipping.
- Jog, zero, spindle control and job running over USB serial, with a simulator to try it out.
- Reconnects after a lost link and offers to restore work zero.
- Saved settings, profiles and a list of your tools.
- Runs on a PC or a Raspberry Pi next to the machine, with optional webcam view.

**Tested on a Genmitsu Prover (GRBL).** Other GRBL 1.1 machines, such as FoxAlien, use the same
protocol and should work, but have not been tried. The Makera Carvera is not supported; see
[what it would take](docs/carvera.md).

## Screenshots

| | |
| --- | --- |
| ![Board tab: blank on the CNC table](docs/screenshots/board.png) **Board** – the blank and design on the table | ![Toolpaths on the board](docs/screenshots/paths.png) **Paths** – generated toolpaths |
| ![Tool list](docs/screenshots/tools.png) **Tools** – your bits and job settings | ![Probed surface in 3D](docs/screenshots/surface.png) **Probe** – the measured surface |

## Getting started

```sh
cargo run --release          # then open http://127.0.0.1:8087/
```

Options: `--port 8087`, `--sim-speed 20` (how much faster than real time the simulator runs).

Building on Linux needs `libudev-dev`. To use a USB port your user needs to be in the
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
- If the CNC is not listed under **6 · Machine**, check the cable and press **Rescan USB**.

### Build it yourself

From a checkout on a Linux PC:

```sh
deploy/build-pi.sh      # static 64-bit binary
deploy/make-card.sh     # Raspberry Pi only: writes Raspberry Pi OS Lite + the app to /dev/mmcblk0 (erases it)
deploy/update.sh user@pi-address   # later: push a new build to the Pi
deploy/package.sh       # make the release archive in dist/ (add x86_64 for a PC)
```

`make-card.sh` expects the OS image in `~/Downloads/cncdrive-pi/`. A card made this way
answers at `http://cnc.local/`, and SSH accepts the login password you set while writing
it, or your key.

## Workflow

1. **Board** – blank size, copper thickness, board thickness, side, rotation, position.
2. **Files** – drop in Gerber copper and outline layers and Excellon drill files, or
   a single `.zip` holding them. From a zip only copper, outline and drill files are taken,
   and one with copper in it replaces the files already loaded.
   Loading files moves the design to the corner by work zero; change the offsets, or tick
   **Centre on blank**, on the Board tab to put it elsewhere.
3. **Tools** – keep a list of your bits, pick from it for each job; cutout, optional copper clearing.
4. **Paths** – generate, inspect, download G-code (one file per tool).
5. **Probe** – measure the surface over the area being cut; the heightmap is applied to the G-code.

6. **Milling** – run each operation in turn, and see which are done.

The machine controls stay in the right-hand column on every tab: connect, jog, zero, probe Z,
spindle. The webcam picture sits below them.

![Milling a board: isolation running over the probed heightmap, with the machine controls and webcam on the right](docs/screenshots/milling.png)

**Depth steps** on the Tools tab makes the V bit reach its depth in several shallower cuts
(two by default), going round each outline again without lifting.

**If tracks or pads come out too thin, the bit is cutting too deep.** A V bit cuts wider the
deeper it goes. Probe the board and leave **Apply heightmap** ticked, check Z zero, and if need
be reduce **Depth past copper** on the Tools tab. **Gap left beside copper** there adds a safety
margin, which is narrowed only in the places where tracks are too close to allow it.

Work zero (X0 Y0) is the lower-left corner of the blank. For the bottom side, turn the
board over left-to-right.
The bottom side, mirrored, is the default; a design with only top copper opens on the top. Z0 is the copper surface.

The board view shows the CNC table with a 10 mm grid. The grid is a sense of scale only; it is not used for positioning.
Where the blank is drawn on the table is set on the **Board** tab; it affects only the drawing.

### Cutout without an outline file

If there is no outline layer a board edge is generated: a rectangle, a rounded
rectangle, or a contour following the design, a set margin outside all copper (both
sides) and holes. "Ignore outline file" forces this. With rounded corners the sides are
moved out as far as needed to keep the margin at the corners.

### Keeping track

The Run list numbers the operations and marks each as done, stopped part-way, running or
next. The marks survive a page refresh. They are cleared by **New board**, by changing the
design files or blank size, and when the server restarts.

### Changing tools

After fitting a new bit, jog it 1–3 mm above the board, clip on the probe lead and press
**Probe Z zero**. With a heightmap loaded it returns to the map's first point, so leave
copper there.

## Tool list

**3 · Tools** holds the bits you own. V bits carry their feed, plunge and spindle speed and drills their plunge, peck and spindle speed: open a bit in
the list to edit them. Choose the bit for a job from the dropdown. Depth, passes and overlap
belong to the job and are set there.

## Depth steps

Nothing goes through the board in one pass. Drills peck down a step at a time (set on each
drill, 0.5 mm by default), lifting out to clear chips. The end mill cuts in layers
(**3 · Tools → Depth step**, 0.4 mm by default).

## Double-sided boards

Tick **Double-sided** and two pin holes are added: above and below the board on the blank's
centre line, or at both sides if there is no room. They run first and go into the
spoilboard. Fit pins that do not stand above the board. After the first side, turn the board
over left-to-right onto the pins, keep the XY zero, select the other side, zero Z and probe
again. Drilling and cutout are marked as done for both sides. Cut the board out last.

## Settings and profiles

Settings are saved on the computer running CNCDrive as you change them, and restored when
it starts: `~/.config/cncdrive/settings.json`, or `/var/lib/cncdrive/` on the Pi
(`--data-dir` overrides). **1 · Board → Profile** saves and loads named sets of all
settings, for different materials or bits.

## Spindle

**6 · Machine** has manual On, Reverse and Off with a speed setting. The maximum is read
from the controller (`$30`); set the job speed under **3 · Tools** to match it. Manual
control is locked while a job runs: use STOP.

## Webcam

If the computer running CNCDrive has a USB (UVC) webcam, its picture appears under the machine
controls; click it to enlarge, or use the **Camera** button to hide it. The camera
only runs while a page is showing it. Raspberry Pi ribbon-cable cameras are not supported.

## Alarms

When GRBL raises an alarm the job is dropped and a red bar shows the reason, with
**Reset** (soft reset) and **Unlock** (`$X`). After a limit alarm only Reset is heard;
follow it with Unlock. If position may have been lost, set zero and probe again.

### Lost connections

If the controller stops answering for 5 seconds, any job is stopped and CNCDrive waits
another 25 seconds on the open port. After that, or if the USB port disappears, it keeps
reopening the port until the machine returns (also under a new name such as `ttyUSB1`), or
until you press **Stop trying** or Disconnect. A stopped job is never resumed by itself.

### Work zero after a reconnect

Reopening the USB port restarts the controller, which then counts from wherever the head
is. CNCDrive saves the work position as the machine moves (`position.json` in the data
folder). If contact ended in an error (lost link, crash or power cut, an unexpected
controller reset, or disconnecting during an alarm or a job) it offers to **Restore** work
zero on reconnecting. After an ordinary Disconnect or shutdown there is no offer: set zero
again. Run, Probe and Go to XY zero wait until you Restore or Discard.

Restoring is only right if the head has not moved meanwhile. Motors without holding
current can be pushed, and Z can sag, so probe Z again. If contact was lost while moving,
or after a hard-limit alarm, the saved figure is approximate: check it or set zero afresh.
Homing (`$H`) while the offer is showing drops it, as it renumbers the machine's position.

## Safety

- Tested on a Genmitsu Prover. On any machine, for the first run remove the bit (or zero Z
  well above the board), keep a hand on the power switch, and check jog directions.
- STOP (or Esc) does a feed hold then a soft reset. It is not an emergency stop: it
  relies on the computer and USB link.
- Drilling and cutout go through the board: use a sacrificial layer.
- By default the server listens on 127.0.0.1 only. `--listen` requires `--password-file`.
  Requests from other origins are refused.

## Limits

- Gerber aperture blocks (`%AB`) and aperture transforms (`%LM/LR/LS`) are rejected.
- Routed arcs in drill files are not supported.
- Without pin holes there is no alignment between the two sides.
- Loaded files and the heightmap last as long as the server runs (the heightmap can be
  exported).

## Layout

| Path | Contents |
| --- | --- |
| `src/gerber.rs`, `src/excellon.rs` | file parsers |
| `src/geom.rs` | polygon union and offsetting |
| `src/project.rs` | settings, placement, auto-cutout |
| `src/cam.rs` | isolation, clearing, drilling, cutout |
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
