# Next session

Start from the private v0.1.0 tag and the [roadmap](ROADMAP.md).

## First priority: automatic reflecta strip scanning

Start with a user-loaded strip and one **Scan strip** action. Detect the leader and the first exposed frame, refine the frame border with measured fine motion, and show the proposed gate. Scan exposures in order, keep the selected focus, verify each RGB16 TIFF before the next advance, and stop at the physical end. Keep the last confirmed index, registration and filename so an interruption can be reconciled without overwriting a frame. Use a removable test strip to verify long leaders, blank exposures, partial end frames, a lost index and cancellation. The first release offers individual controls for these operations. [Implementation and acceptance criteria](https://github.com/Maierhofer-Technology/SilverCraft/issues/10)

## Following work

- Add a scanner driver catalog and in-app, user-selected installation. Start with one independently packaged backend, verify installation on all six platform targets, and test offline startup, update, rollback and removal. See [driver packages](docs/architecture.md#on-demand-driver-packages).
- Measure the full 1250 ppi sensor width. The current 1775-pixel gate can trim a fraction of a millimeter from a wide exposure. Verify the wider window, calibration mask and first and last samples with a resolution target.
- Compare manual focus positions on a target across the film plane. The unit returns to position 0 after acquisition. Characterize autofocus separately and measure fine transport in both directions, including backlash and behavior near strip ends.
- Verify maximum-resolution acquisition, mounted slides, and interrupted acquisition recovery. Record repeatability on a second machine and physical Windows and Linux USB bindings.
- Exercise the Epson V850 Pro transparency unit. Evaluate infrared and linear DNG once model-specific calibration and independent readers are available.
- Before a public preview, complete the name and third-party review and activate CodeRabbit. See open GitHub milestones for ownership and test criteria.
