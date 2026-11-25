# Plonk Scan

Open `CasCADeScan.xcodeproj` in Xcode. Select your development team under
Signing & Capabilities, then build and run on a LiDAR-equipped iPhone or iPad
Pro running iOS 17 or later. Object mode also checks support for on-device
Object Capture and photogrammetry. Grant camera access when prompted.

- **Object** uses the guided camera view. Frame the object, tap Detect object,
  adjust the bounding box, then tap Start scanning. Walk slowly around a
  stationary, well-lit object. Finish and build the scan after completing a
  pass. The app reconstructs a reduced mesh on the device.
- **Room or surface** uses ARKit's reconstructed scene mesh. Move slowly
  to capture coverage, then tap Export scan. The exported surface includes
  all mesh anchors collected by that session.
- **Quick measure** uses a surface raycast for each tap. It reports the
  straight-line distance between the two hits in millimetres.

Share both the OBJ and its same-name JSON through AirDrop or Save to Files.
The latter records the mesh bounding dimensions in mm and the hardware model
identifier. The export converts metres to mm, rotates Y-up coordinates to
Z-up and places the bottom centre at the origin. Keep in mind that the
sidecar reports the scanner's estimated size. Compare a physical dimension
before designing a tight fit.

## Using a scan on Mac

1. Choose **File → Import Scan…**. Try
   [controller.obj](../../examples/scans/controller.obj). Keep its JSON
   beside it and ⌘-click to select both if macOS requires explicit file access.
   Third-party OBJ and PLY files are interpreted as mm, Z-up.
   The importer accepts triangular meshes, convex polygon faces and point
   clouds. PLY supports ASCII, little-endian and big-endian formats.
2. The translucent references live on the Scans layer. Use the layer's eye
   or the Inspector to show and hide them. In the Inspector, compare
   **Mesh size** and **Scanner size**. For the sample, both should read
   **82 × 50 × 18 mm**.
3. Toggle **Measure scan** in the Inspector and click two nearby mesh
   vertices. Esc leaves scan measurement. The existing Measure tool remains
   available for solid bodies.
4. Use **Box around scan** to create an open-top OCCT solid. Clearance is
   measured from each side of the scan to the cavity. Wall thickness sets
   the four side walls and the floor. The 1 mm clearance and 2 mm walls give
   the sample an 84 × 52 mm cavity and an 88 × 56 × 24 mm outer box. Use
   the regular Enclosure tools on the resulting solid.

The scan mesh is a session reference. Save the OBJ and JSON separately and
re-import them after reopening a scene. The generated enclosure saves with
the scene, and the solid exports contain the enclosure alone. The reference
uses a translucent overlay, so a scan may still show over an intersecting
solid. Hide the layer to inspect the solid by itself.

Run the export transform check from the checkout root on a Mac:

```sh
xcrun --sdk macosx swiftc apps/ios-scan/Sources/ScanExport.swift apps/ios-scan/Tests/ExportCheck.swift -o /tmp/cascade-export-check && /tmp/cascade-export-check
```
