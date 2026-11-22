# Inspect recorded airflow

1. Open `examples/drilled-block.cadscene` and choose **Simulation → Airflow → Run airflow**.
2. Select **Inspect airflow** after the run. Playback pauses at the current timestamp. Use the same playback slider to compare times.
3. Choose **Speed** or **Pressure**, then **Top** or **Side**. The slice is aligned with the wind, which travels from left to right. **Height** moves the top slice up or down. **Crosswind** moves the side slice across the part. Both distances are measured from the centre of the model's bounds in wind coordinates.
4. Click the colour map to move the probe. The magenta marker shows the same point in the 3D viewport. The readout shows the total air speed relative to the part, the signed velocity along the wind, and the pressure above or below the inlet pressure. Solid cells are dark and have no probe reading.
5. **Copy CSV** copies the recorded sample times, the probe's CAD coordinates, the speed, and the pressure to the clipboard. In **Moving part** mode the probe follows the part, so its world coordinates change with time.

The speed map is coloured relative to the inlet speed. Pressure is plotted as the pressure coefficient, Cₚ = Δp / (½ ρ U²). The solver obtains Δp from the isothermal lattice relation p = ρ cₛ² and uses air density of 1.204 kg/m³ to display differences in Pa. The map uses a fixed colour scale so a colour represents the same value at each timestamp. The probe-history graph displays its own minimum and maximum. [Isothermal lattice pressure relation](https://zaguan.unizar.es/record/1884/files/TUZ_0009_IES_01.pdf?version=1)

The measurements sample between cell centres and recorded timestamps. Each grid represents the part at its own cell spacing, which limits detail on thin walls and in small passages.

## Aerodynamic forces

After a run, select a body in the outliner and enable **Aerodynamic forces**. The orange arrow shows the resultant direction. The graph shows drag along the wind, sideways force and force up in the wind-aligned basis, in micronewtons. The same timeline drives the readouts and the graph. Arrow length is relative to peak force on that body over the recording.

The solver sums the momentum exchanged each time a fluid population reflects at a solid boundary. It uses body ownership from the voxelized geometry and scales the force to newtons with the air density, cell spacing and time step. The preview uses a stair-stepped solid boundary and a finite tunnel with periodic transverse boundaries. Shared solid grid cells disable individual force readouts. If a stability check fails after recording begins, playback ends at the last valid sample. [Momentum exchange method](https://www.mdpi.com/1099-4300/17/12/8240)

### Sphere benchmark

Run `cargo test --release -p cad-sim creeping_flow_sphere_drag -- --nocapture`. The benchmark directly exercises the same collision, reflection and force accumulation at a lower lattice inflow speed than the app uses. It uses an analytic sphere sampled at cell centres, a diameter-based Reynolds number of 0.1 and matched physical tunnel proportions at each spacing. The drag and Stokes reference below are in lattice units. Drift compares the last sample to the sample three quarters of the way through the solve. [Stokes sphere drag](https://ntrs.nasa.gov/api/citations/19930093914/downloads/19930093914.pdf)

| Cells per diameter | Drag | Stokes reference | Error | Final-quarter drift |
| --- | ---: | ---: | ---: | ---: |
| 5 | 0.03223438 | 0.02617994 | +23.13% | 0.05% |
| 7.5 | 0.07788628 | 0.05890486 | +32.22% | 0.03% |

Still air gave zero force. The finer grid increased the measured error, so these results establish the sign and a settled estimate at each resolution. They do not establish grid convergence or engineering accuracy. The reference formula uses an isolated sphere in the creeping-flow limit. In a separate app-path test, a 20 × 10 × 8 mm block at 0.08 m/s gave +0.6651 µN along world X at 0° yaw and −0.6651 µN at 180° yaw.

## Release on wheels

Run **Wind past part**, then choose **Release on wheels**. Select the body in the outliner, enter its mass in grams, choose a rolling direction in the world XY plane and press **Release**. The part starts from rest. Pause, replay or scrub the recorded interval, or press **Reset** to restore the original viewport pose. The saved model and its undo history are independent of the preview.

The motion uses the force component along an ideal level track with negligible wheel inertia and rolling resistance. The force history comes from the run with the body held in place. On the Mac, the drilled-block fixture at 0.08 m/s, yaw 90° and a demonstration mass of 0.02 g travelled 25.5 mm along +Y after 1.00 s. Reset returned the part to its starting point. The automated reversal check for the plain block at 0.01 g gave +34.65 mm and −34.65 mm.
