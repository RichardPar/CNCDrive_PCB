# CNCDrive user manual

CNCDrive mills a printed circuit board on a GRBL 1.1 machine from a web page. This manual
takes you from a KiCad design to a finished board. For installing the program, see the
[README](../README.md#getting-started).

- [Before you start](#before-you-start)
- [The screen](#the-screen)
- [Milling a board](#milling-a-board)
- [Changing bits](#changing-bits)
- [Double-sided boards](#double-sided-boards)
- [When something goes wrong](#when-something-goes-wrong)
- [Settings and profiles](#settings-and-profiles)

## Before you start

You need:

- the machine, connected by USB to the computer running CNCDrive;
- a copper-clad blank, fixed flat over a sacrificial layer, because drilling and cutout go
  right through;
- a V bit for the tracks, drills for the holes and an end mill for the cutout;
- a probe lead with a clip for the bit and one for the copper;
- your design as Gerber and Excellon drill files.

**Safety.** **STOP** in the top bar (or the Esc key) halts the machine, but it depends on the
computer and the USB link, so it is not an emergency stop. Keep the machine's power switch
within reach. On a new machine, make the first run with no bit fitted and check that each
jog button moves the way you expect.

## The screen

![A job running](screenshots/machine.png)

- **Left:** six tabs, in the order you use them, and the settings for the chosen tab.
- **Middle:** the board on the machine table. The buttons above it fit the view, switch to a
  3D view of the probed surface, turn the design and choose the side. The tick boxes show
  and hide layers.
- **Right:** the machine controls, on every tab, with the webcam picture below them if a USB
  webcam is attached. Click the picture to enlarge it.
- **Top:** the machine's state and position, progress, **Pause**, **Resume** and **STOP**.
  Pause holds the movement; the spindle keeps turning.

The screenshots here use the built-in simulator, a KiCad demo board and a drawn webcam
picture.

## Milling a board

### 1. Set up the blank

![Board tab](screenshots/board.png)

On **1 · Board** choose the blank's size, **Copper thickness** (1 oz is 35 µm) and **Board
thickness** (the nominal figure, copper included).

**Work zero, X0 Y0, is the lower-left corner of the blank.** **Side to mill** starts at
**Bottom (mirrored)**, the usual choice for a single-sided board.

**CNC table** only affects the drawing. The 10 mm grid is there for scale.

### 2. Load the design

![Files tab](screenshots/files.png)

On **2 · Files**, drop in a `.zip` of your plot folder, or the files one by one: the copper
layer or layers, the board outline (Edge.Cuts) and both drill files (plated and
non-plated). Plot them all from the same origin.

A zip holding copper replaces whatever was loaded. Check the role shown under each file.

The design is placed next to work zero. To put it elsewhere, change **Offset X** and
**Offset Y** on the Board tab, or tick **Centre on blank**. **⟲ Rotate** and **⟳ Rotate**
above the board view turn the whole design a quarter turn.

If there is no outline file, a board edge is generated around the design. Choose its shape
under **3 · Tools → Cutout**.

### 3. Choose tools and cutting settings

![Tools tab](screenshots/tools.png)

The **Tool list** holds the bits you own. Open a V bit or drill to set its feed, plunge and
spindle speed. Then pick a bit for each job from the lists below.

| Setting | What it does | Default |
| --- | --- | --- |
| Depth past copper | How much deeper than the copper the V bit goes | 0.03 mm |
| Gap left beside copper | Safety margin between the groove and your tracks | 0.05 mm |
| Depth steps | Number of cuts to reach full depth | 2 |
| Passes, Pass overlap | Extra laps to widen the groove | 2, 30 % |
| Remove unused copper | Mills away the areas your design leaves bare | off |
| Breakthrough | How far drills and cutout go below the board | 0.3 mm |
| Mill holes over | Larger holes are milled with the end mill instead of drilled | 3 mm |
| Holding tabs | Bridges that keep the board in place during cutout | 4 |

A V bit cuts **wider the deeper it goes**. The line under these settings shows the depth and
the width that result. Make sure the bit selected matches the one you fit: angle and tip
both matter.

**Remove unused copper** keeps a ground fill, because that is copper in your design. It
clears keep-outs, such as the space under an antenna, and other bare areas wide enough for
the end mill. It adds a **Copper clearing** job.

### 4. Connect and set work zero

In the right-hand column choose the machine's **USB port** (the list starts on
**Simulator**) and press **Connect**. If the port is missing, check the cable and press
**Rescan USB**.

Jog the bit over the lower-left corner of the blank and press **Set XY zero**. Then lower it
to 1–3 mm above the copper. **Step mm** and **Feed mm/min** set the size and speed of each
jog; Z refuses steps over 10 mm.

### 5. Probe the surface

No blank is perfectly flat, and the isolation cut is less than 0.1 mm deep. Probing
measures the surface so the bit can follow it.

![Probe tab](screenshots/probe.png)

1. Clip the probe lead to the bit and to the copper.
2. On **4 · Probe**, check the point spacing (10 mm by default; use 5 mm for a warped board).
3. Press **Probe the surface**.

Only the area being cut is probed. The first point becomes Z zero. Every point is probed
twice, with a third reading if the two differ by more than 0.02 mm.

![Probed surface in 3D](screenshots/surface.png)

When it finishes, look at the heatmap or press **Surface 3D**. A real board changes
gradually. **A single spot that stands out is usually swarf, dust or a bad contact.** If the
message says **CHECK BEFORE MILLING**, clean the board there, make sure it is held down, and
probe again.

**Export** saves the heightmap to a file. Do this if the job may outlast the program: the
heightmap and the loaded files are lost when CNCDrive restarts. **Import** it again only if
the board has not moved and work zero is unchanged.

**Take the probe clip off the bit before milling.**

### 6. Generate and check the toolpaths

![Paths tab](screenshots/paths.png)

On **5 · Paths** press **Generate toolpaths**, and read any warnings. Places marked with a
red circle are too narrow for the cut and would stay shorted: reduce **Depth past copper**,
use a finer bit or change the design. A warning about substituted drill sizes means the
chosen drill is being used for holes of other sizes.

**Download G-code** saves a job for use in another sender.

### 7. Run the jobs

On **6 · Milling** the jobs are listed in the order to run them:

1. Pin holes (double-sided boards)
2. Isolation milling
3. Copper clearing (if ticked)
4. Drilling, one job for each drill size
5. Slots and large holes
6. Board cutout

Leave **Apply heightmap** ticked. For each job, fit the bit named on its card, zero Z (see
[Changing bits](#changing-bits)) and press **Run**.

**Read the question before you confirm.** It should say *The heightmap will be applied*. If
it says **NO HEIGHTMAP** or **HEIGHTMAP SWITCHED OFF**, the board will be cut as if it were
perfectly flat.

![A real board being isolated](screenshots/milling.png)

Cards are marked done, stopped or running. **New board** clears the marks for the next
blank. After cutout, cut through the holding tabs with a knife and file them smooth.

### Re-milling an area

If part of the board did not cut through, cut just that part again, a little deeper. Leave
the board clamped, with the same V bit and XY zero.

1. On **6 · Milling**, press **Re-mill area** on the **Isolation milling** card, beside
   **Run again**, and drag a box on the board. The grooves that will be cut are shown in
   yellow.
2. Set **Deeper by mm** (0.03 mm to start with). It is added to the normal depth, so to go
   deeper still on a second try, enter a larger figure. The groove gets a little wider too.
3. Press **Cut this area**.

Only the grooves inside the box are cut, in a single pass, following the heightmap.

## Changing bits

A new bit sits at a different height, so set Z again. Keep XY zero as it is.

1. Fit the bit and jog it 1–3 mm above the board.
2. Clip on the probe lead.
3. Press **Probe Z zero**, then remove the clip.

With a heightmap loaded, **Probe Z zero** goes back to the map's first point, so there must
still be copper there. **Set Z zero here** instead takes the bit's present height as the
surface, allowing for the heightmap at that spot.

## Double-sided boards

1. Tick **Double-sided** on the Board tab. Two pin holes are added on the centre line.
2. Run **Pin holes** first. They go into the sacrificial layer. Push in pins that stand no
   higher than the board.
3. Probe, isolate and drill the first side.
4. Turn the board over left-to-right onto the pins. **Keep XY zero.**
5. Choose the other side, probe again and isolate it.
6. Cut the board out last: it cannot be turned over afterwards.

## When something goes wrong

### Tracks or pads are too thin

The bit is cutting too deep, or is not the one selected. Check Z zero and the bit's angle
and tip, check it is tight in the collet, and reduce **Depth past copper**.

### Some areas are not cut through

The bit is too high there.

1. Check the **Run** question says the heightmap will be applied.
2. Increase **Depth past copper**, for example to 0.08 mm.
3. Look at the heatmap for an isolated spot, and probe more closely.

You can run isolation again with more depth, as long as XY zero and the board have not
moved.

**Do not probe a partly milled board.** A point on a cut-off pad or a bare groove makes no
contact, and the bit keeps going down.

### Probing stops

- **"The probe readings at one spot disagree":** check the clips, clean the board and make
  sure it cannot move.
- **ALARM 4 or 5:** the probe was already touching, or never made contact. Check the lead and
  that the bit started 1–3 mm above the copper.

### Alarms

The job is dropped and a red bar gives the reason. Clear the cause, then press **Unlock**;
press **Reset** first if Unlock has no effect. If the machine may have lost its position,
set zero and probe again.

### Lost connection

If the controller stops answering for 5 seconds the job stops, and CNCDrive keeps trying to
reconnect until it succeeds or you press **Stop trying**. A stopped job never resumes by
itself.

Reconnecting restarts the controller, which then counts from wherever the head is. After an
error CNCDrive offers to **Restore** work zero. Restore only if the head has not been moved
or bumped, then check with **Go to XY zero** (bit well clear of the board) and probe Z
again.

## Settings and profiles

Settings are saved as you change them. **1 · Board → Profile** saves and loads named sets of
settings, for different materials or bits.

The spindle can be run by hand from the right-hand column. **Reverse** works only if your
controller has the direction output wired.
