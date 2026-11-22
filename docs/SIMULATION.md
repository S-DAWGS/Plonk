# CasCADe simulation preview

## External airflow preview

Open **Simulation → Airflow** and select **Run airflow**. Set the angle, relative speed and 1–5 second recording length. Playback starts after the initial pressure pulse has had time to settle. The timestamp and scrubber use simulated seconds. The moving tracers are advected using the recorded fields. Optional streamlines show the instantaneous flow direction and use colour to show speed relative to the inlet.

Choose **Moving part** to prescribe a constant heading and speed for the visible solids through still air. The solver runs in the part's reference frame, with air coming from the opposite direction. Rendering transforms the geometry and tracer positions back to the world frame. **Follow part** moves the camera with the body. This mode models rigid translation through free air. Wheel rotation and ground interaction require moving-wall boundary conditions.

High-speed rejections report the requested Reynolds number, grid spacing, relaxation time and supported speed range. If a field starts to diverge, the panel reports the first failed limit, measured value, step and time, and marks the cell on the viewport. A red marker is shown for failures with a location. The low-Mach check limits relative density variation to 8% after warm-up.

The solver voxelizes the tessellated solids on a uniform Cartesian grid and advances a D3Q19 two-relaxation-time lattice Boltzmann model. It uses stationary halfway bounce-back walls, a uniform equilibrium inlet, a zero-gradient outlet and periodic transverse boundaries with clearance around the solids. Air has a kinematic viscosity of 1.50 × 10⁻⁵ m²/s. The app checks lattice relaxation rates and density variation and reports the supported speed range when a case exceeds the grid limits. Draft and Fine use 12 and 16 cells across the largest span of the visible geometry in wind coordinates. Thin features and passages can be lost at either resolution. The result is a coarse transient preview. Quantitative drag, turbulence and splash prediction require additional models and validation. [Ginzburg, Verhaeghe and d’Humières, TRT formulation](https://www.global-sci.com/cicp/article/view/5523) · [Krastins et al., D3Q19 boundary conditions and midway wall location](https://doi.org/10.1002/fld.4856)

Automated checks cover uniform free stream, symmetric block deflection and wake speed deficit, analytical periodic and wall-bounded shear diffusion, and CAD voxelization with an open bore. The viewport scenario uses the bundled drilled block at 0.08 m/s, with a one-second recording on Draft.

## Viewport inlet preview

Use **Inlet** to set a circular air or water inlet, speed in m/s, and direction in yaw and pitch. Pick a point on a visible surface or the active workplane for the inlet. A second pick sets the target and travel distance. Lines show imposed trajectories up to first contact with visible tessellated solids. Animation is slowed for readability. Pressure and velocity solutions are available in the separate laminar **Pipe** analysis.

Open **Simulation** from the toolbar or search for it with **⌘K**. It opens on demand and runs only when you press **Run preview**. Editing the inputs invalidates the displayed result until you run again. Cases are session settings.

## Tension preview

Choose the reference bar or select a plain, axis-aligned block and choose **Selected block**. CasCADe applies a uniform tensile traction on the +X face. Enter force in newtons, Young’s modulus in MPa and Poisson’s ratio. **Roller planes** restrain normal displacement on the three minimum-coordinate faces while permitting lateral contraction. **Clamp** restrains all displacement components at the −X face.

The 3D linear-elastic solver splits each cell into six linear tetrahedra. It assembles the stiffness and consistent triangular face loads, solves the free displacement components by preconditioned conjugate gradients, checks force balance, and compares loaded-face displacement on two mesh sizes. The viewport can show peak element von Mises stress in bands along the selected block. Clamp-edge peaks can move as the mesh is refined. The material model assumes small strains and homogeneous isotropic elasticity. Yield, contact, buckling, anisotropy and fracture require different models.

The benchmark uses a **100 × 10 × 2 mm** bar at **1,000 N**, **E = 200,000 MPa**, and **ν = 0.3**. For roller supports, `F/A = 50 MPa` and `FL/(EA) = 0.025 mm`. Tests verify these values across 6, 48 and 384 tetrahedra and check that the −X reaction balances the load. Benjamin Müller’s doctoral dissertation, sections 2.2 and 6.2.1, uses the same normal-displacement constraints for a 3D tension example. The CasCADe benchmark exercises the linear-elastic case with its own dimensions and loads. [Doctoral dissertation, University of Duisburg-Essen](https://duepublico2.uni-due.de/servlets/MCRFileNodeServlet/duepublico_derivate_00039230/dissertation_bmueller.pdf)

## Pipe-flow preview

Enter the inside diameter and length of a straight, circular pipe. Pick the approximate 20 °C water or air preset, or enter the fluid’s density and dynamic viscosity at its operating temperature. Specify flow rate in L/min, mean speed in m/s or pressure drop in Pa. The panel reports the other quantity, Reynolds number, mean speed and the velocity profile from centre to wall.

The numerical model uses radial finite volumes for the steady axial momentum equation. It integrates flux through concentric rings with a no-slip wall and checks the result against Hagen–Poiseuille. The model assumes fully developed, incompressible, laminar flow of a single Newtonian fluid with constant properties. The preview refuses cases with Reynolds number of 2,300 or higher. Entrance effects, changing cross sections, bends, turbulence, compressibility and mixed phases require a general CFD model.

For the default water preset and a 10 mm inside diameter, 1,000 mm length and 0.25 L/min, the analytical pressure drop is **17.010480 Pa**. With 32 rings it is **16.993885 Pa**, a **0.09756%** difference. With 64 rings the error drops to **0.02441%**. Tests exercise both flow-controlled and pressure-controlled boundary conditions. D’Rose’s TU Eindhoven thesis uses Poiseuille flow as an analytical OpenFOAM check in Appendix A. Chukwubiadam Okwuikpo’s doctoral work compares CFD-based calibration with wind-tunnel and hydraulic-pipeline measurements. That comparison is a reference for checking a future general solver against physical data. [TU Eindhoven thesis](https://research.tue.nl/files/152136551/0930799_RDRose_Thesis.pdf) · [Doctoral dissertation, University of Huddersfield](https://eprints.hud.ac.uk/id/eprint/34990/) · [NASA CFD verification and validation](https://www.grc.nasa.gov/WWW/wind/valid/tutorial/overview.html)
