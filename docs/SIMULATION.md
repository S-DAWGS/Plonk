# Plonk simulation preview

## External airflow preview

Open **Simulation → Airflow** and select **Run airflow**. Set the angle, relative speed and 1–5 second recording length. Playback starts after the initial pressure pulse has had time to settle. The timestamp and scrubber use simulated seconds. The moving tracers are advected using the recorded fields. Optional streamlines show the instantaneous flow direction and use colour to show speed relative to the inlet.

Choose **Moving part** to prescribe a constant heading and speed for the visible solids through still air. The solver runs in the part's reference frame, with air coming from the opposite direction. Rendering transforms the geometry and tracer positions back to the world frame. **Follow part** moves the camera with the body. This mode models rigid translation through free air. Wheel rotation and ground interaction require moving-wall boundary conditions.

High-speed rejections report the requested Reynolds number, grid spacing, relaxation time and supported speed range. If a field starts to diverge, the panel reports the first failed limit, measured value, step and time, and marks the cell on the viewport. A red marker is shown for failures with a location. The low-Mach check limits relative density variation to 8% after warm-up.

The solver voxelizes the tessellated solids on a uniform Cartesian grid and advances a D3Q19 two-relaxation-time lattice Boltzmann model. It uses stationary halfway bounce-back walls, a uniform equilibrium inlet, a zero-gradient outlet and periodic transverse boundaries with clearance around the solids. Air has a kinematic viscosity of 1.50 × 10⁻⁵ m²/s. The app checks lattice relaxation rates and density variation and reports the supported speed range when a case exceeds the grid limits. Draft and Fine use 12 and 16 cells across the largest span of the visible geometry in wind coordinates. Thin features and passages can be lost at either resolution. The result is a coarse transient preview. Quantitative drag, turbulence and splash prediction require additional models and validation. [Ginzburg, Verhaeghe and d’Humières, TRT formulation](https://www.global-sci.com/cicp/article/view/5523) · [Krastins et al., D3Q19 boundary conditions and midway wall location](https://doi.org/10.1002/fld.4856)

Automated checks cover uniform free stream, symmetric block deflection and wake speed deficit, analytical periodic and wall-bounded shear diffusion, and CAD voxelization with an open bore. The viewport scenario uses the bundled drilled block at 0.08 m/s, with a one-second recording on Draft.

## Enclosure temperature field

Open **Simulate → Heat Field**. Choose the visible enclosure body, set the ambient air temperature, select PLA or PETG, and enter watts under **Heat sources**. The grid includes visible solids, including separate lids. Hide bodies outside the box and choose a cell size small enough to resolve the walls and vents. **Solve temperature field** runs in the background. The **Top** and **Side** sliders move the slice along Z and Y, respectively. Hover over the slice for the temperature and CAD coordinates, or click to pin the probe. **Jump to hottest** selects the layer containing the peak. **Mean and peak by body** reports both values for each voxel owner and for the air.

Heat can calculate warm-up and cool-down at the same time for enclosures with several parts. Heat Field and Airflow automatically use multiple CPU cores on larger grids.

For a scene with an attached PCB, **Enclosure Tools → PCB box links** builds an open-top enclosure around the board and component envelopes. Set the clearance, wall thickness and minimum standoff. Select the inside floor to add posts under the PCB mounting holes. Select the mating wall and a connector to cut its opening. Connector dimensions come from the modeled courtyard and height, so allow room for the plug. These tools use the PCB’s current position and orientation in the scene.

**Enclosure Tools → Port cutout** cuts a standard connector opening (USB-C, Micro-USB, USB-A, DC barrel jack or 3.5 mm audio) through the picked wall at the offset, with 0.3 mm clearance each side by default and a Rotate 90° option, as one undo step.

In **Heat Field**, the scene’s PCB substrate gets a separate **PCB conductivity** input. The default is 0.35 W/m·K, a bulk isotropic estimate for bare FR-4. Adjacent solid cells exchange heat, so a component touching the board can heat the substrate. The grid must resolve the thin parts and their contact. Copper traces, stack-up anisotropy and thermal contact resistance are outside this preview. [Isola FR406 data sheet](https://wellerpcb.com/wp-content/uploads/2024/06/high-performance-PCB-base-laminate-data-sheet-ISOLA-FR406.pdf)

The steady solver uses D3Q19 momentum, D3Q7 temperature, two-relaxation-time collisions and a Boussinesq force in +Z. A harmonic link conductivity transfers heat between neighboring materials, with halfway no-slip walls. Air voxels open to the grid boundary exchange with a stationary ambient reservoir. The vent treatment approximates opening resistance. Unpowered solids use the selected wall conductivity of 0.13 W/m·K for PLA or 0.20 W/m·K for PETG. Powered solids use an assumed 10 W/m·K heat spreader. Exposed faces use a combined exterior film of 10 W/m²·K, and enclosed surfaces exchange radiation along the six grid normals using a grey-surface approximation. Air properties are constant. Cell size, assumed conductivity and film coefficients, and the low-Mach approximation limit the preview. The solve reports the maximum temperature change at its last convergence check. Solver steps are iterations, with no physical warm-up timeline.

### Differentially heated square cavity

The same lattice ran on a 40 × 1 × 40 grid with a periodic span, no-slip walls, fixed hot and cold side-wall temperatures, insulated floor and ceiling, and Pr = 0.71. The values below are the mean hot-wall Nusselt number calculated from a one-sided wall temperature gradient. The largest relative error was 1.52%, below the 5% target. [De Vahl Davis, 1983](https://doi.org/10.1002/fld.1650030305)

| Rayleigh number | Reference Nu | Measured Nu | Relative error | Steps |
| ---: | ---: | ---: | ---: | ---: |
| 1,000 | 1.118 | 1.11804 | 0.004% | 6,000 |
| 10,000 | 2.243 | 2.25203 | 0.403% | 7,000 |
| 100,000 | 4.519 | 4.58760 | 1.518% | 11,000 |

### Closed PLA enclosure

The enclosure measures 60 × 40 × 30 mm outside, with 2 mm walls, one centered 15 × 15 × 5 mm heater supplying 1 W, 30 °C ambient and no vents or fan. The quick estimate came from the independent Thermal panel's lumped solver at commit `97c696c`, using the same dimensions. On a 2 mm grid the voxelized heater occupies 16 × 16 × 6 mm, so its quick-estimate comparison uses those dimensions. The comparison uses **rise above ambient**, which makes the percentage independent of the choice of Celsius or Kelvin. These are cross-checks against a second model, with no physical calibration.

| Grid | Heater mean | Heater peak | Quick estimate | Difference in peak rise | Exterior heat loss | Steps |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 2 mm | 108.58 °C | 109.00 °C | 96.68 °C | 18.49% | 0.99935 W | 12,600 |
| 1 mm | 117.19 °C | 117.74 °C | 103.36 °C | 19.61% | 0.99823 W | 35,300 |

At 1 mm, the air samples on the centreline above and below the heater read 110.72 °C and 64.17 °C. The 1 mm solve took 112 s on the Mac, with a last-check change of 0.00193 °C. A second 2 mm run with one 12 × 8 mm opening low and another high on the opposite wall lost 0.02806 W through the vents and 0.97117 W through the walls. Its peak was 108.76 °C. Run the solver checks from the workspace.

```sh
~/.cargo/bin/cargo test --locked --release -p cad-sim de_vahl_davis_cavity -- --nocapture
~/.cargo/bin/cargo test --locked --release -p cad-sim closed_pla_enclosure -- --include-ignored --nocapture
```

## Viewport inlet preview

Use **Inlet** to set a circular air or water inlet, speed in m/s, and direction in yaw and pitch. Pick a point on a visible surface or the active workplane for the inlet. A second pick sets the target and travel distance. Lines show imposed trajectories up to first contact with visible tessellated solids. Animation is slowed for readability. Pressure and velocity solutions are available in the separate laminar **Pipe** analysis.

Open **Simulation** from the toolbar or search for it with **⌘K**. It opens on demand and runs only when you press **Run preview**. Editing the inputs invalidates the displayed result until you run again. Cases are session settings.

## Tension preview

Choose the reference bar or select a plain, axis-aligned block and choose **Selected block**. Plonk applies a uniform tensile traction on the +X face. Enter force in newtons, Young’s modulus in MPa and Poisson’s ratio. **Roller planes** restrain normal displacement on the three minimum-coordinate faces while permitting lateral contraction. **Clamp** restrains all displacement components at the −X face.

The 3D linear-elastic solver splits each cell into six linear tetrahedra. It assembles the stiffness and consistent triangular face loads, solves the free displacement components by preconditioned conjugate gradients, checks force balance, and compares loaded-face displacement on two mesh sizes. The viewport can show peak element von Mises stress in bands along the selected block. Clamp-edge peaks can move as the mesh is refined. The material model assumes small strains and homogeneous isotropic elasticity. Yield, contact, buckling, anisotropy and fracture require different models.

The benchmark uses a **100 × 10 × 2 mm** bar at **1,000 N**, **E = 200,000 MPa**, and **ν = 0.3**. For roller supports, `F/A = 50 MPa` and `FL/(EA) = 0.025 mm`. Tests verify these values across 6, 48 and 384 tetrahedra and check that the −X reaction balances the load. Benjamin Müller’s doctoral dissertation, sections 2.2 and 6.2.1, uses the same normal-displacement constraints for a 3D tension example. The Plonk benchmark exercises the linear-elastic case with its own dimensions and loads. [Doctoral dissertation, University of Duisburg-Essen](https://duepublico2.uni-due.de/servlets/MCRFileNodeServlet/duepublico_derivate_00039230/dissertation_bmueller.pdf)

## Pipe-flow preview

Enter the inside diameter and length of a straight, circular pipe. Pick the approximate 20 °C water or air preset, or enter the fluid’s density and dynamic viscosity at its operating temperature. Specify flow rate in L/min, mean speed in m/s or pressure drop in Pa. The panel reports the other quantity, Reynolds number, mean speed and the velocity profile from centre to wall.

The numerical model uses radial finite volumes for the steady axial momentum equation. It integrates flux through concentric rings with a no-slip wall and checks the result against Hagen–Poiseuille. The model assumes fully developed, incompressible, laminar flow of a single Newtonian fluid with constant properties. The preview refuses cases with Reynolds number of 2,300 or higher. Entrance effects, changing cross sections, bends, turbulence, compressibility and mixed phases require a general CFD model.

For the default water preset and a 10 mm inside diameter, 1,000 mm length and 0.25 L/min, the analytical pressure drop is **17.010480 Pa**. With 32 rings it is **16.993885 Pa**, a **0.09756%** difference. With 64 rings the error drops to **0.02441%**. Tests exercise both flow-controlled and pressure-controlled boundary conditions. D’Rose’s TU Eindhoven thesis uses Poiseuille flow as an analytical OpenFOAM check in Appendix A. Chukwubiadam Okwuikpo’s doctoral work compares CFD-based calibration with wind-tunnel and hydraulic-pipeline measurements. That comparison is a reference for checking a future general solver against physical data. [TU Eindhoven thesis](https://research.tue.nl/files/152136551/0930799_RDRose_Thesis.pdf) · [Doctoral dissertation, University of Huddersfield](https://eprints.hud.ac.uk/id/eprint/34990/) · [NASA CFD verification and validation](https://www.grc.nasa.gov/WWW/wind/valid/tutorial/overview.html)

# Trust notes: what each analysis assumes

Every analysis shows a small grey "Assumes: ..." line with a "?" that explains more on hover. The wording lives in one table, `crates/cad-view/src/sim_trust.rs`. Each section below says what the analysis models, how it works in plain words, what it assumes, where it stops being useful and when not to trust it. Accuracy figures are the ranges the checks in the test suite support, not guarantees.

### Trust: Airflow

**Models** air moving past or around visible solids, or a part moving through still air.
**Method** a lattice Boltzmann solver (D3Q19, two-relaxation-time) on a coarse grid of 12 or 16 cells across the part, with bounce-back walls.
**Assumes** air at 1.5 × 10⁻⁵ m²/s, low speed (density change under 8%), no turbulence model.
**Limits** thin walls and small gaps can vanish on the grid. Checked against uniform free stream, shear decay, and creeping-flow sphere drag.
**Do not trust** drag, force or splash numbers, or anything above the supported speed range shown in the panel.

### Trust: Inlet

**Models** straight-line trajectories from a circular inlet to first contact with a solid.
**Method** geometry only: rays along the chosen yaw and pitch.
**Assumes** nothing about pressure, drag or gravity. Speed only sets animation pace.
**Do not trust** it as flow physics. Use Pipe or Airflow.

### Trust: Stress

**Models** how much a solid bends under one clamped face and one loaded face.
**Method** linear elastic, small-strain tetrahedra on a voxel approximation of the solid. Stress is the average per cell.
**Assumes** one homogeneous material, no yielding, no contact, no buckling.
**Hand check** a 100 × 10 × 10 mm bar, E = 200 000 MPa, 10 N at the tip: PL³/3EI = 0.0200 mm. The solver gives about 0.0179 mm at 64 cells (-10%) and within 5% at 96 cells.
**Do not trust** peak stress at the clamp edge or sharp corners (grid dependent), or deflections of thin features that span only one or two cells.

### Trust: Print strength

**Models** a printed part as layers: a stiffer shell, an infill core, and weaker bonds between layers.
**Method** orthotropic stiffness from PLA/PETG coupon data, shell and infill blended by volume (infill sets stiffness linearly and strength by its square), failure when stress passes the in-layer or through-layer limit.
**Assumes** the coupon numbers match your printer, filament and speed. The through-layer limit is your bond ratio (default 0.6) times the in-layer strength.
**Limits** about ±30% on first-failure load at best. Linear scaling of the load, no fatigue, creep or heat softening.
**Do not trust** it as a safety certificate. Print and test anything that holds weight over people.

### Trust: Pipe

**Models** steady laminar flow in a straight circular pipe.
**Method** radial finite-difference solution of the momentum equation, compared with the closed form.
**Hand check** Hagen–Poiseuille: Δp = 128 μ L Q / (π D⁴). For water in a 10 mm, 1 m pipe at 0.25 L/min this is 16.98 Pa, and the test holds the solver to within 0.02 Pa. Peak speed is twice the mean.
**Assumes** fully developed Newtonian flow at one temperature, smooth wall.
**Do not trust** it with bends, valves, roughness, or Reynolds number at or above 2300 (the panel refuses these).

### Trust: Heat

**Models** how hot a printed box and the parts inside get, and how long it takes.
**Method** a lumped heat network: each body is one temperature, linked by textbook formulas for still-air convection, infrared, wall conduction (k·A/t), vents (chimney flow) and fans.
**Hand check** conduction through a 60 × 40 × 2 mm PLA plate (k = 0.13) is G = 0.156 W/K, so 1 W gives 6.41 K across it.
**Assumes** still air outside unless you set wind, one temperature per part, 30 °C room by default.
**Limits** temperature rise within about ±30%.
**Do not trust** it for the last degree, for parts with their own heatsink, or near the print material's softening point without a safety margin.

### Trust: Heat field

**Models** the temperature of air and solids inside an enclosure on a voxel grid.
**Method** a lattice solver with buoyancy for the air, heat links between neighbouring materials, vents against an ambient reservoir, and exterior film plus radiation.
**Assumes** constant air properties, bulk FR-4 for the board (0.35 W/m·K), no copper traces or contact resistance, steady state.
**Checks** differentially heated cavity within 1.52% of De Vahl Davis; closed box loses 99.9% of its watts through the exterior; the lumped estimate differs by about 19% in peak rise.
**Do not trust** it with cells larger than the thinnest wall, or read grid steps as seconds.

### Trust: Flex

**Models** the first bending frequency of a uniform rectangular cantilever with an optional tip mass.
**Method** f = (1 / 2π) √(k / m_eff), with k = 3EI/L³ and m_eff = tip mass + 0.236 × beam mass.
**Hand check** 100 × 10 × 2 mm, E = 2000 MPa, 1240 kg/m³, 10 g tip: I = 6.667×10⁻¹² m⁴, k = 3 × 2×10⁹ × 6.667×10⁻¹² / 10⁻³ = 40 N/m, m_eff = 0.010 + 0.236 × 0.00248 = 0.010585 kg, f = 9.78 Hz.
**Assumes** an ideal clamp, no damping.
**Limits** about ±5% for slender beams. **Do not trust** it for short, thick or tapered beams, or a flexible mount.

### Trust: Tipping

**Models** the first angle at which a body tips over a base edge.
**Method** angle = atan(half base / height of the centre of mass), for a level rectangular footprint.
**Hand check** a 20 mm cube with the centre in the middle tips at atan(10/10) = 45°; with the centre 5 mm closer to one edge it tips toward that edge at atan(5/10) = 26.57°.
**Assumes** gravity only, even density, a rigid body, no friction.
**Do not trust** it with cable pulls, attached mass or hollow shells where the centre of mass is not where CAD says.

### Trust: Euler buckling

**Models** the load at which an ideal slender circular column starts to bow sideways.
**Method** critical load = pi^2 E I / (K L)^2, with I = pi d^4 / 64 and K = 1 for pinned ends, 0.699 fixed-pinned, 0.5 fixed-fixed and 2 fixed-free.
**Hand check** a 5 mm rod, 100 mm long, E = 3000 MPa, pinned at both ends: I = 30.68 mm^4, so the load is about 90.8 N.
**Assumes** a perfectly straight, centred, elastic column that is long enough for Euler theory.
**Do not trust** it as a safe load: crookedness, creep, print layers and short stubby columns all lower the real figure.

### Trust: Circuit test

**Models** DC voltages and currents in a schematic, and checks every part against its ratings.
**Method** modified nodal analysis: Kirchhoff's current law at each net plus one equation per voltage source. Resistors are linear, diodes use a simple curve, regulators hold a fixed output.
**Hand check** 5 V across 1 kΩ + 2 kΩ: I = 1.667 mA, the middle net is 3.333 V.
**Assumes** DC steady state, ideal wires, capacitors open, nothing changes over time.
**Do not trust** it for noise, timing, start-up, or analog accuracy tighter than a few percent.

### Trust: Motion

**Models** a part moving on a hinge or slider, with the tightest gap and first collision along the way. The release-on-wheels preview moves a body along a level track.
**Method** rigid-body poses on the tessellated mesh; release preview integrates the recorded force exactly between samples (a = F/m).
**Hand check** 100 g under 10 mN reaches 0.1 m/s and 50 mm in 1 s.
**Assumes** rigid parts, no friction or wheel inertia.
**Do not trust** it for flexing clips or loose joints. The mesh edges limit gap accuracy.

### Trust: Fit check

**Models** the gap you will get once printed, from your own measurements.
**Method** modelled gap minus the printer error you measured on a test print.
**Assumes** the same printer, material and slicer settings as the test print.
**Do not trust** it after changing filament, nozzle or settings without measuring again.
