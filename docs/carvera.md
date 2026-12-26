# Carvera support: what would be needed

Status: **not started**. Written 26 December 2026.

## Short answer

It is feasible, but the Carvera is not a GRBL machine. It runs a Smoothieware-based
firmware and, in current Makera form, talks in binary frames. It needs its own support
rather than a new port setting.

The target discussed: stock Makera firmware, USB connection, full control from CNCDrive.
There is no Carvera to test with yet, so development should wait for one.

## What is known

These facts come from the community controller's source and documentation, not from
Makera or a real machine.

| Subject | Finding | Source |
|---|---|---|
| Frame layout | `0x8668`, length (2), type (1), payload, CRC (2), `0x55AA`; big-endian | [framing.py][framing] |
| Length and CRC | Length = payload + 3. CRC-16 CCITT (poly `0x1021`, initial 0) over length, type and payload | [framing.py][framing] |
| Frame types | `A1` one realtime byte, `A2` command line, `81` status, `90` console text, `B0`–`B6` file transfer | [framing.py][framing], [makera.py][makera] |
| Older protocol | A plain newline text protocol also exists; the controller detects which to use | [detector.py][detector] |
| USB | 115200 baud, 8N1 | [USBStream.py][usb] |
| Tool change | `M6 T<n>`; `T0` is the wireless probe. Tool length is measured afterwards | [M-codes][m6] |
| Spindle | `M3 S<rpm>`, `M5`; reverse is not wired on a stock machine | [M-codes][mcodes] |
| Coordinates and probing | `G10 L2 P1`, `G38.2`, `G30`; `G32` probes a grid and applies its own compensation | [G-codes][gcodes] |

### Not confirmed

- That **stock** firmware uses exactly the framing above.
- The status report format and state names.
- Jogging, unlock, alarm and error messages, homing behaviour.
- The reply format of a probe move.
- Work area of the Carvera and the Carvera Air.

## Work needed

1. **Confirm the protocol.** Study Makera's
   [communication modules](https://github.com/MakeraInc/CarveraFirmware/tree/master/src/modules/communication),
   then record the replies to harmless queries from a real machine.
2. **Protocol layer** (new `src/machine/carvera.rs`): framing, and a `Transport` that turns
   frames into lines and back.
3. **Machine type.** Add a GRBL or Carvera setting. `src/machine/mod.rs` assumes GRBL
   throughout (`$$`, `$#`, `$J`, `$X`, soft reset, character counting), so those parts must
   move behind a per-machine layer. The connection check in `src/machine/serial.rs` needs a
   Carvera version.
4. **Running jobs.** Makera's controller uploads a file to the machine and plays it, rather
   than sending it line by line. Doing the same changes progress, pause, stop and
   reconnection: a job would carry on if the USB link dropped.
5. **Tool changes.** Give each tool in the tools list a tool number and emit `M6` in the
   G-code (`src/store.rs`, `src/cam.rs`, `src/gcode.rs`).
6. **Probing.** Use the wireless probe for Z zero and the heightmap. Keep CNCDrive's
   compensation (`src/heightmap.rs`) and make sure the machine's own is off, so the
   surface is not corrected twice.
7. **Work zero restore** (`src/machine/journal.rs`). Check how homing affects it before
   enabling it for the Carvera; it may not be needed.
8. **Simulator** for the Carvera, so the above can be tested without the machine.

## Risks and testing

A simulator can only reflect what we believe the machine does, so none of this counts as
working until it has run on a Carvera. The tool changer is the main hazard: a wrong tool
number or length can crash the spindle.

Test in this order, with no cutting tool until the last step:

1. Connect and read status.
2. Jog and set work zero.
3. Probe.
4. Change tools.
5. Run a job in the air, then try stop and unplugging USB.
6. Cut copper.

## Licensing

The stock [firmware](https://github.com/MakeraInc/CarveraFirmware) and the community
firmware are GPL-3.0, and the [community controller](https://github.com/Carvera-Community/Carvera_Controller)
is GPL-2.0. CNCDrive is licensed for non-commercial use, which the GPL does not allow to
be combined with its code. Write the support from protocol facts only and copy no code.

[framing]: https://raw.githubusercontent.com/Carvera-Community/Carvera_Controller/develop/carveracontroller/protocols/framing.py
[makera]: https://raw.githubusercontent.com/Carvera-Community/Carvera_Controller/develop/carveracontroller/protocols/makera.py
[detector]: https://raw.githubusercontent.com/Carvera-Community/Carvera_Controller/develop/carveracontroller/protocols/detector.py
[usb]: https://raw.githubusercontent.com/Carvera-Community/Carvera_Controller/develop/carveracontroller/USBStream.py
[gcodes]: https://carvera-community.gitbook.io/docs/firmware/supported-commands/gcodes
[mcodes]: https://carvera-community.gitbook.io/docs/firmware/supported-commands/mcodes
[m6]: https://carvera-community.gitbook.io/docs/firmware/supported-commands/mcodes/tool-change.md
