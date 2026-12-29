# CNCDrive user manual

CNCDrive runs a GRBL 1.1 machine from a web page. It has four modes, chosen on the first
page: **PCB**, which takes you from a KiCad design to a finished board, **Flat**, which cuts
shapes from an SVG or DXF drawing into sheet material, **3D**, which carves an STL or STEP
model out of a block, and **Spoilboard**, which flattens the wasteboard and puts a grid of holes in it. For installing the program, see the
[README](../README.md#getting-started).

![The first page](screenshots/home.png)

The CNCDrive logo at the top of each mode takes you back to the first page.

- [Before you start](#before-you-start)
- [The screen](#the-screen)
- [PCB milling](#pcb-milling)
- [Flat milling](#flat-milling)
- [3D milling](#3d-milling)
- [Spoilboard](#spoilboard)
- [When something goes wrong](#when-something-goes-wrong)
- [Machines](#machines)
- [Settings and profiles](#settings-and-profiles)

## Before you start

You need the machine, connected by USB to the computer running CNCDrive, and bits to suit
the job.

**Safety.** **STOP** in the top bar (or the Esc key) halts the machine, but it depends on the
computer and the USB link, so it is not an emergency stop. Keep the machine's power switch
within reach. On a new machine, make the first run with no bit fitted and check that each
jog button moves the way you expect.

**Closing the page does not stop the machine.** Once a job has started it runs to the end,
and shows its progress when you open the page again.

## The screen

![A job running](screenshots/machine.png)

- **Left:** numbered tabs, in the order you use them, and the settings for the chosen tab.
- **Middle:** the work on the machine table. The buttons above it fit the view and show or
  hide what is drawn.
- **Right:** the machine controls, on every tab, with the webcam picture below them if a USB
  webcam is attached. Click the picture to enlarge it.
- **Top:** the machine's state and position, progress, **Pause**, **Resume** and **STOP**.
  Pause holds the movement; the spindle keeps turning.

### Connecting and setting zero

In the right-hand column choose the machine's **USB port** (the list starts on
**Simulator**) and press **Connect**. If the port is missing, check the cable and press
**Rescan USB**.

Jog the bit over the point that is to be X0 Y0, usually the lower-left corner of the work,
and press **Set XY zero**. Z zero is set as each mode describes. **Step mm** and **Feed
mm/min** set the size and speed of each jog; Z refuses steps over 10 mm.

### Tool list

The **Tool list** is shared by all four modes. Add each bit you own by type (**V carve**,
**Drill**, **End mill**, **Ball nose** or **Surfacing**) and size, then open it to set its
feed, plunge and spindle speed. Which bits a job can use depends on the job.

The screenshots here use the built-in simulator, a KiCad demo board and a drawn webcam
picture.

## PCB milling

This takes a KiCad design to a finished board. You need:

- a copper-clad blank, fixed flat over a sacrificial layer, because drilling and cutout go
  right through;
- a V bit for the tracks, drills for the holes and an end mill for the cutout;
- a probe lead with a clip for the bit and one for the copper;
- your design as Gerber and Excellon drill files.

The tick boxes above the board show and hide layers, and the buttons there also switch to a
3D view of the probed surface, turn the design and choose the side.

### 1. Set up the blank

![Board tab](screenshots/board.png)

On **1 · Board** choose the blank's size, **Copper thickness** (1 oz is 35 µm) and **Board
thickness** (the nominal figure, copper included).

**Work zero, X0 Y0, is the lower-left corner of the blank.** **Side to mill** starts at
**Bottom (mirrored)**, the usual choice for a single-sided board.

Your machine's name and size are set on the right (see
[Machines](#machines)). The 10 mm grid is there for scale.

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
| Depth past copper (clearing) | How much deeper than the copper the end mill goes | 0.03 mm |
| Breakthrough | How far drills and cutout go below the board | 0.3 mm |
| Mill holes over | Larger holes are milled with the end mill instead of drilled | 3 mm |
| Holding tabs | Bridges that keep the board in place during cutout | 4 |

A V bit cuts **wider the deeper it goes**. The line under these settings shows the depth and
the width that result. Make sure the bit selected matches the one you fit: angle and tip
both matter.

**Remove unused copper** keeps a ground fill, because that is copper in your design. It
clears keep-outs, such as the space under an antenna, and other bare areas wide enough for
the end mill. It adds a **Copper clearing** job. It has its own **Depth past copper**, so you
can set the end mill's depth without changing the width of the V bit's groove.

### 4. Set work zero

[Connect](#connecting-and-setting-zero), jog the bit over the lower-left corner of the blank
and press **Set XY zero**. Then lower it to 1–3 mm above the copper.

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

### Changing bits

A new bit sits at a different height, so set Z again. Keep XY zero as it is.

When a job ends the bit lifts 20 mm above the work before going back to X0 Y0, to leave room
for the collet spanner. Change **Tool change lift** under **Machine** to suit: lower it if Z
runs into its top stop.

1. Fit the bit and jog it 1–3 mm above the board.
2. Clip on the probe lead.
3. Press **Probe Z zero**, then remove the clip.

With a heightmap loaded, **Probe Z zero** goes back to the map's first point, so there must
still be copper there. **Set Z zero here** instead takes the bit's present height as the
surface, allowing for the heightmap at that spot.

### Double-sided boards

1. Tick **Double-sided** on the Board tab. Two pin holes are added on the centre line. They are
   3.175 mm, the same as the [spoilboard holes](#spoilboard) start at, so one size of pin fits
   both. If you change one and not the other, a warning offers to bring them into line or to
   drill new spoilboard holes. The pins go in the holes the **Pin holes** job drills for this
   board; they are not placed on the spoilboard grid.
2. Run **Pin holes** first. They go into the sacrificial layer. Push in pins that stand no
   higher than the board.
3. Probe, isolate and drill the first side.
4. Turn the board over left-to-right onto the pins. **Keep XY zero.**
5. Choose the other side, probe again and isolate it.
6. Cut the board out last: it cannot be turned over afterwards.

## Flat milling

![The layers of the example drawing](screenshots/flat-layers.png)

Choose **Flat** on the first page. The five tabs on the left are used in order; the machine
controls on the right are the same as for a board. `docs/examples/sign.svg` is a small name
plate with one layer for each kind of cut, for 6 mm material.

**Flat milling has been run on the simulator only.** Make your first job in the air, with Z
zero set well above the material.

### Draw it

Flat takes **SVG** and **ASCII DXF** files.

**DXF:** its layers are used as they are. Lines and arcs that meet end to end are joined into
outlines. Lines, arcs, circles, ellipses, polylines, splines and blocks are read; text,
dimensions and hatches are skipped. A file that does not state its units is taken to be in
millimetres. Layers that are switched off or frozen are marked as hidden.

**SVG:** put the shapes that are to be cut the same way on one layer (Inkscape) or in one top-level
group (other programs). A drawing with neither is split by colour.

- Set the page size in millimetres, so that the size is read correctly.
- Convert text to paths (Inkscape: **Path → Object to Path**) and unlink clones.
- Profiles and pockets need closed shapes. A shape inside another is a hole in it, or an
  island left standing in a pocket.
- Holes to be drilled are circles.

### 1. Stock

Give the material's width and height, and say what Z zero is set on:

- **The spoilboard** (for wood and boards): you probe the top of the material afterwards, so
  the thickness is measured for you.
- **Top of material** (for sheet metal, or a flat piece of known thickness): give the
  thickness.

**Cut through by** is how far a cut right through goes into the spoilboard. **Touch plate
thickness** is for material that does not conduct: stand a metal plate under the bit when
probing and give its thickness. Leave it at 0 when the bit can touch the metal itself.

X0 Y0 is the lower-left corner of the material.

### 2. Design

Drop in the drawing and **check the size shown** against what you drew. To make it bigger or
smaller, give a **Scale %**, or the **Width** or **Height** wanted. Turn it with the
**⟲ Rotate** and **⟳ Rotate** buttons, or type any angle in **Rotation**. **As drawn** goes
back to the original, as does loading a drawing again. Set where the shapes go by
dragging them on the view, or with **From left edge** and **From front edge**. Dragging works
on this tab only; the middle mouse button always moves the view.

### 3. Layers

For each layer choose the **Cut**:

| Cut | What it does | Tool |
| --- | --- | --- |
| Cut out (outside the line) | the part keeps its drawn size | end mill |
| Cut inside the line | the opening keeps its drawn size | end mill |
| Cut on the line | the middle of the tool follows the line | end mill or V bit |
| Pocket | clears everything inside the shapes | end mill |
| Engrave | follows the line, shallow | V bit or end mill |
| Drill circles | a hole at each circle; an end mill bores circles larger than itself | drill or end mill |
| Ignore | nothing | |

A circle more than twice as wide as the end mill is bored round its edge only, which leaves
a loose core in the middle. Use a bigger bit, or put it on a **Pocket** layer instead.

Then the tool, the **Depth** (or **Right through**), the **Depth per pass**, the **Stepover**
for a pocket, and **Holding tabs** for a profile. Tabs are left only when the cut goes right
through.

**Thick lines.** An SVG line has a thickness, shown on the view. Where a layer has closed
lines, **Edge of … mm line** says which part of them is the shape you mean: the **Inside**
edge, the **Centre** (the usual choice) or the **Outside** edge. Inside is towards the middle
of the shape that line goes round, for each line by itself. The cut is then worked out from
that edge: **Cut outside** with **Outside edge** keeps the whole of the line on the part. Open
lines are always followed along the centre, and DXF drawings have no thickness.

Each bit in the **Tool list** carries its own feed, plunge and spindle speed. Open it and
set them for your material: the starting values are meant for circuit boards.

The choices are remembered by layer name, so a changed drawing can be loaded again.

### 4. Paths

Press **Generate toolpaths**, look at them on the drawing and read any warnings. Generate
again after changing anything. They are listed in the order to run: engraving, holes,
pockets, inside cuts, then outside cuts.

### 5. Zero, probe and mill

![Ready to mill](screenshots/flat.png)

Clamp the material, connect, jog to its lower-left corner and press **Set XY zero**.

**Wood, with zero on the spoilboard.** Planks are often warped, and two touches are enough:

1. Put the bit over bare spoilboard, within 3 mm, with the touch plate under it, and press
   **Probe Z zero**.
2. **Lift Z well clear** before moving: the bit ends just above the spoilboard, below the top
   of the material.
3. Jog over the **highest point** of the plank, come down to within 3 mm, place the plate and
   press **Probe material top**.

The measured height becomes the thickness. Passes start from the highest point, and cuts
right through stop just below the spoilboard surface. Pockets and engraving are also
measured from the highest point, so they are shallower where the plank is lower.

**Thin aluminium and other metal sheet.** Choose **Top of material** on the Stock tab, leave
the touch plate at 0 and clip the probe leads to the bit and the metal. **Probe levels**
touches the sheet at a grid of points over the drawing, and the cuts follow it. After a bit
change, **Probe Z zero** goes back to the first point, so the levels still apply.

**Any other flat material.** Choose **Top of material** and press **Probe Z zero** with the
bit where you want zero, or **Set Z zero here**.

Then, on **5 · Milling**, fit the bit named on each job and press **Run**. After a bit change
set Z zero again; the XY zero stays. With zero on the spoilboard that is step 1 only, on
bare spoilboard: the thickness already measured still holds. **New piece** clears the Done
marks.

## 3D milling

Choose **3D** on the first page. The tool comes from above, so it can make anything you can
see looking straight down on the part. The back stays flat.

![A relief placed in its block](screenshots/3d.png)

**Top** shows the block on the machine table; **3D** shows it from any side (drag to turn,
wheel to zoom). Darker is deeper. Red marks places the bit cannot reach.

### 1. Block

Give the block's width, height and thickness, and say where Z zero is: the top of the block,
or the spoilboard. Work zero in X and Y is the block's lower-left corner.

### 2. Model

Drop an STL or STEP file on the page. STL files do not give units, so millimetres are taken;
use **Scale** if the size is wrong. If a STEP file is refused, export STL from your CAD
program instead.

- **Which way up:** turn the model until the side that matters faces up.
- **Size:** width, depth and height change together.
- **Place in the block:** drag the model on the **Top** view, or type the distance from the
  left and front edges. Give how far the model's top is below the block's top, and how much to
  **keep underneath**. That floor holds the part in the block; cut it free by hand afterwards.
  Leave at least a bit's width beside the model.

### 3. Cutting

Add your end mills and ball noses to the **Tool list** and open each to set its feed, plunge,
spindle speed and **cutting length**.

- **Roughing** takes the waste out in levels: **Depth per level** and **Stepover**. It leaves
  a little on for finishing.
- **Finishing** follows the surface in passes a **Stepover** apart. A ball nose gives smooth
  slopes and curves; an end mill gives sharp feet to upright walls. A smaller stepover is
  smoother and takes longer.

For raised lettering and other flat-topped shapes with upright walls, set **Passes run** to
**Around shapes** and use an end mill for both (the same bit will do). Roughing then clears the
background to full depth, and the finishing pass follows each outline from that floor, twice:
a little way off, then on the line. Slopes are followed upwards in levels, **Step up slopes**
apart. The edges come out as smooth as the model's own, with far less travel than passes over
the whole surface.

Either can be left as **none**.

### 4. Check and generate

![The checks and the two jobs](screenshots/3d-paths.png)

**Check and generate toolpaths** tests the model against your block, bits and the machine
chosen on the right:

| Check | If it fails |
| --- | --- |
| Fits the block | make the block bigger, or move, turn or scale the model |
| Within the machine's travel | move the model or block, or check the machine's travel |
| Z travel | the model is too deep for this machine |
| Bit long enough | fit a longer bit, or reduce the model's height |

A failed check means no toolpaths, so nothing can be run. Two things only warn: **overhangs**,
which are left solid, and **detail the bit cannot reach**, shown in red. Without a cutting length
for a bit, its length is not checked and you are told so.

Look at the time for each job. Roughing a deep model takes hours at a low feed; set the
feed in the tool list to suit the material. Tick **Toolpaths** above the drawing to see them.

### 5. Mill

Clamp the block with the clamps clear of the model, set XY zero at its lower-left corner and Z
zero as chosen, fit the roughing bit and press **Run**. After changing to the finishing bit,
set Z zero again; XY zero stays. With zero on the top of the block, roughing removes much of
that top: set Z zero for the second bit on a part of the top still at full height, such as a
corner beyond the model. With zero on the spoilboard this problem does not arise, so prefer it
when changing bits.

## Spoilboard

Choose **Spoilboard** on the first page. It has two separate modes, chosen with the buttons at
the top of the left-hand column:

- **New board** cuts a new wasteboard out of a sheet lying on the old one: its outline and
  four mounting holes, nothing else.
- **Mounted board** works on the board that is fixed to the machine: surfacing, and a grid of
  holes if you tick **Drill a grid of holes too**.

A new board can be surfaced once it is mounted, but it does not have to be, and surfacing
works just as well on any board already there. Both modes use the same width, height and
thickness. X0 Y0 is the lower-left corner of the board.

### New board

![A new board with its four mounting holes](screenshots/newboard.png)

Choose **New board** to make a spoilboard from a sheet, such as MDF, lying on the old one.
The cuts may go on into the old board.

1. **Size:** the width, height and thickness of the new board. The cutter runs outside the
   outline, so the board must be smaller than the machine's travel by at least the cutter's
   width.
2. **Mounting holes:** four, centred on the board. Set how far **apart in X** and **in Y**
   their centres are. Left alone, they suit the Genmitsu 3018's bed, whose T-slots run left to
   right, 45 mm apart, the first and last 22.5 mm from the bed's edges: the holes are near the
   ends in X, and a whole number of 45 mm apart in Y.
3. **Screws:** the hole diameter, and the diameter and depth of the recess for the head. They
   start at a 6.5 mm hole and a 12 mm recess for M6, **half the board's thickness** deep. An M6
   socket head is 6 mm tall, so on a 12 mm board it ends up level with the top: before
   surfacing over it, make the recess deeper than 6 mm by more than you skim, or use a screw
   with a lower head.
4. **Cut:** an end mill no wider than the screw hole, the depth per pass, how far to go into
   the board underneath, and the holding tabs.
5. Hold the sheet down **outside the outline**. Set XY zero where the new board's lower-left
   corner is to be, at least half a cutter in from the sheet's edge and the end of the travel,
   and Z zero on top of the sheet. Run it from **2 · Milling**: the mounting holes are cut first,
   then the outline.
6. Break the board out, trim the tabs, and screw it to sliding nuts in the T-slots,
   centred on the bed front to back so that the holes are over slots.
   **Check the screw length:** it must not bottom out in the T-slot. Under the head there is the
   board's thickness less the recess (half of it with the starting figures), and the rest of the
   screw goes into the T-slot.

The bolts and clamps of the old board must be below its surface where the cutter passes.

### Mounted board

![A grid of holes, with the mounting screws marked](screenshots/spoilboard.png)

Choose **Mounted board**, or press **Board is mounted: go on to surface it** after cutting a
new one.

### Surface

![The surfacing passes](screenshots/surfacing.png)

Set XY zero at the lower-left corner of the board. After fitting a new one, set XY and Z zero
on it afresh.

1. Add the wide cutter to the **Tool list** as type **Surfacing**, with its cutting width. Open
   it to set its feed, plunge and spindle speed; follow the maker's figures.
2. Choose it, and set how much to **skim off**, the **depth per pass** and the **stepover**.
3. Set Z zero on the **highest** point of the spoilboard, fit the bit and, on **Milling**, press
   **Run** on the surfacing job.

The centre of the bit goes right to the edges of the area, so the bit reaches half its width
beyond them. Keep clamps, screws and the frame clear. If low spots are left untouched, skim
more and run it again.

### Holes

The grid is optional: tick **Drill a grid of holes too** to have the **Grid** and **Cutter**
tabs.

1. **Cutter:** choose an end mill or drill, and set the depth per pass. An end mill spirals out
   holes wider than itself and leaves a flat floor. A drill makes only holes of its own size.
2. **Grid:** give the hole diameter and depth, where the first hole's centre is, and the
   spacing. It fits as many holes as it can; type **Columns** or **Rows** to choose, and **As
   many as fit** to go back.
   The diameter starts at 3.175 mm, the same as the [PCB pin holes](#double-sided-boards).
3. **Bolts to miss:** press **Mark bolts on the view** and click where each mounting bolt is,
   or jog the bit over a bolt and press **Bolt is under the bit**. Holes that would come within
   the **keep clear** circle are left out and shown dotted. **Miss the four mounting screws**, ticked to start with, keeps the grid off the screws of a
   board made with **New board** without marking them; untick it if your board is held some
   other way. Bolt heads must be below the
   surface; if any stand proud, raise **Safe Z** above them. Surfacing still passes over the
   marked places, so sink the heads deeper than you skim.
4. Change to the cutter and set Z zero again, on the new surface if you have just surfaced.
   Press **Run** on the holes.

Read the checks before running. The work must be inside the machine's travel and the holes no
deeper than the spoilboard left after surfacing, or nothing can be run.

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

### A 3D model cannot be milled

Read the failed check: it says whether the block, the travel, the depth or the bit's length
is the trouble. If a STEP file is refused when you load it, export STL instead.

### Z runs into its top stop

Lower **Tool change lift** under **Machine**, or set Z zero with less height used up.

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

## Machines

At the top of the right-hand column, **Machine** opens to show its name, the **Travel** in X,
Y and Z (how far the tool can move), the **Bed** width and depth, and the **Tool change lift**.
The travel limits what may be run;
the bed is only drawn, centred under the travel.

The drop-down also lists known machines you have not set up yet: choosing one adds it with its
published travel. These are the Genmitsu Prover (300 × 180 × 45 mm) and the FoxAlien Vasto XL
(600 × 600 × 100 mm). Check the travel against your own machine before relying on it. The
Vasto XL figures have not been tried on a real one.

**New…** adds a machine, starting with the sizes on screen, and changes you then make belong
to the machine chosen. The one used last is chosen again at the next start. Changing machine
discards probed heightmaps. Loading a job profile leaves the machine as it is.

## Settings and profiles

Settings are saved as you change them. In PCB milling, **1 · Board → Job profile** saves and
loads named sets of settings, for different materials or bits.

The spindle can be run by hand from the right-hand column. **Reverse** works only if your
controller has the direction output wired.
