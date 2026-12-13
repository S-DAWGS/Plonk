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
