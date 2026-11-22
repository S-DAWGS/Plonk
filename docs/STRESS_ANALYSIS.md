# Static stress preview

Open a single solid and go to **Simulation → Stress**. Use **Pick support** to clamp a face, then **Pick load** to distribute a force over a different face. Enter the total force in newtons. Use **Aim force** to point the gold arrow toward a location in the viewport, or enter exact yaw and pitch angles. **Flip force** reverses the direction. Solve, switch between **Tension**, **Compression**, and **Displacement**, and use **Probe surface** to read displacement and both extreme principal stresses at a point on the model.

The solver uses linear elastic, small-strain 3D tetrahedra on a Cartesian approximation of the actual closed CAD solid. The clamp and the load are mapped from the selected CAD faces to the grid boundary. A probe shows the nearest cell’s averaged displacement and the principal values of that cell’s average stress tensor. A clamp edge can create a mesh-sensitive stress concentration. Use successive grid resolutions to see how much deflection and stress change. Compare gridded volume to CAD volume, especially around small holes, fillets and thin walls.

## Materials and comparison

For an isotropic material, enter Young’s modulus and Poisson’s ratio. For **Wood**, **3D print**, or **Carbon laminate**, enter effective engineering constants from the specimen or laminate’s measurements or datasheet. Directional cases use one homogeneous orthotropic material. Print settings and constituent fibre properties alone do not determine these constants. The laminate uses effective stiffness through the full thickness. This preview models elastic deformation, with no strength, ply-by-ply, delamination, or failure calculation. [Engineering constants and Poisson reciprocity](https://abaqus.uclouvain.be/English/SIMACAEMATRefMap/simamat-c-linearelastic.htm)

The material axes are red (1), green (2), and blue (3). Wood uses grain, radial, and tangential axes. Printed parts use two in-layer axes and a through-layer axis. Laminates use two in-plane references and the thickness direction. To compare orientation, solve Study A, choose **Duplicate study**, change only the material yaw, pitch, or roll in Study B, and solve again. Both deflections appear below the result. Studies are held in the current app session.

## Measured checks

| Fixture | Setup | Result |
|---|---|---|
| 100 × 10 × 10 mm cantilever | Clamp X−, 10 N toward −Z on X+, E = 200,000 MPa, ν = 0.30 | Beam formula 0.020000 mm. At 40 cells along X, 0.015865 mm (−20.67%). At 80 cells, 0.018737 mm (−6.32%). |
| Filleted L-bracket | Clamp the base underside, load the upright top toward +X with 20 N and use 72 cells along X | The gridded volume was 6474.000 mm³ against 6472.583 mm³ from CAD. The support reaction balanced the 20 N load in both orientations. |
| Filleted L-bracket orientation study | Same geometry and load. Synthetic orthotropic constants for the numerical check | Material pitch 0° gave 0.168341 mm deflection. Material pitch 90° gave 0.025945 mm. |
| Drilled block on the Mac | Clamp a side, load the top toward −Z with 20 N, isotropic defaults, 24 cells along X | The viewport displayed a spatial stress map. One surface probe read 0.000066 mm displacement and principal stresses from −0.1102 to +0.8219 MPa. |

The cantilever comparison uses the free-end deflection PL³/(3EI). [End-loaded cantilever reference](https://ocw.mit.edu/courses/1-050-solid-mechanics-fall-2004/fd4eff39aec922b8c07660006f40686e_pset04_11.pdf)

To repeat the bracket comparison, set E1/E2/E3 to 12,000/2,000/1,200 MPa, G12/G23/G31 to 1,000/600/800 MPa, and ν12/ν23/ν31 to 0.20/0.20/0.08. These values are test inputs for exercising material rotation.
