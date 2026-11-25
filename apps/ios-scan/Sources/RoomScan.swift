import ARKit
import RealityKit
import SwiftUI

@MainActor
final class RoomScan: ObservableObject {
    enum Mode { case surface, measure }
    @Published var hint = ""
    @Published var canSave = false
    @Published var distance: Float? = nil
    private(set) weak var view: ARView?
    private var mode: Mode = .surface
    private var points: [SIMD3<Float>] = []
    private var markers: [AnchorEntity] = []

    func attach(_ view: ARView, mode: Mode) {
        self.view = view
        self.mode = mode
        let configuration = ARWorldTrackingConfiguration()
        configuration.worldAlignment = .gravity
        configuration.sceneReconstruction = .mesh
        configuration.planeDetection = [.horizontal, .vertical]
        view.environment.sceneUnderstanding.options = []
        view.debugOptions = mode == .surface ? [.showSceneUnderstanding] : []
        view.session.run(configuration)
        view.addGestureRecognizer(UITapGestureRecognizer(target: self, action: #selector(tap(_:))))
        hint = mode == .surface ? "Move slowly to scan the surrounding surfaces." : "Tap the first point on a surface."
    }

    func update() {
        let frame = view?.session.currentFrame
        canSave = frame?.anchors.contains { $0 is ARMeshAnchor } ?? false
        if case .limited(.insufficientFeatures) = frame?.camera.trackingState {
            hint = "Move slowly toward a textured, well-lit surface."
        } else if mode == .surface {
            hint = canSave ? "Scan more surfaces or export what you have." : "Move slowly to scan the surrounding surfaces."
        } else {
            hint = points.count == 1 ? "Tap the second point." : "Tap a surface to start a measurement."
        }
    }

    @objc private func tap(_ recognizer: UITapGestureRecognizer) {
        guard mode == .measure, let view else { return }
        let location = recognizer.location(in: view)
        guard let hit = view.raycast(from: location, allowing: .estimatedPlane, alignment: .any).first else {
            hint = "No surface here. Move closer and try again."
            return
        }
        if points.count == 2 { reset() }
        let p = hit.worldTransform.columns.3
        let point = SIMD3(p.x, p.y, p.z)
        points.append(point)
        let anchor = AnchorEntity(world: point)
        anchor.addChild(ModelEntity(mesh: .generateSphere(radius: 0.004),
                                   materials: [SimpleMaterial(color: .systemYellow, isMetallic: false)]))
        view.scene.addAnchor(anchor)
        markers.append(anchor)
        if points.count == 2 { distance = simd_distance(points[0], points[1]) * 1_000 }
        update()
    }

    func reset() {
        markers.forEach { $0.removeFromParent() }
        markers.removeAll()
        points.removeAll()
        distance = nil
        hint = "Tap the first point on a surface."
    }

    func snapshot() throws -> ScanMesh {
        guard let frame = view?.session.currentFrame else { throw ScanError.emptyMesh }
        var mesh = ScanMesh()
        for case let anchor as ARMeshAnchor in frame.anchors {
            let geometry = anchor.geometry
            let vertices = geometry.vertices
            let faces = geometry.faces
            let base = UInt32(mesh.vertices.count)
            mesh.vertices.reserveCapacity(mesh.vertices.count + vertices.count)
            for i in 0..<vertices.count {
                let raw = vertices.buffer.contents() + vertices.offset + i * vertices.stride
                let p = anchor.transform * SIMD4(
                    raw.loadUnaligned(as: Float.self),
                    raw.loadUnaligned(fromByteOffset: 4, as: Float.self),
                    raw.loadUnaligned(fromByteOffset: 8, as: Float.self), 1
                )
                mesh.vertices.append(SIMD3(p.x, p.y, p.z))
            }
            guard faces.indexCountPerPrimitive == 3, [2, 4].contains(faces.bytesPerIndex) else { continue }
            func index(_ i: Int) -> UInt32 {
                let raw = faces.buffer.contents() + i * faces.bytesPerIndex
                return base + (faces.bytesPerIndex == 2
                    ? UInt32(raw.loadUnaligned(as: UInt16.self))
                    : raw.loadUnaligned(as: UInt32.self))
            }
            for i in 0..<faces.count {
                mesh.triangles.append(SIMD3(index(i * 3), index(i * 3 + 1), index(i * 3 + 2)))
            }
        }
        guard !mesh.triangles.isEmpty else { throw ScanError.emptyMesh }
        return mesh
    }
}

struct CameraSurface: UIViewRepresentable {
    let state: RoomScan
    let mode: RoomScan.Mode
    func makeUIView(context: Context) -> ARView {
        let view = ARView(frame: .zero, cameraMode: .ar, automaticallyConfigureSession: false)
        state.attach(view, mode: mode)
        return view
    }
    func updateUIView(_ view: ARView, context: Context) {}
    static func dismantleUIView(_ view: ARView, coordinator: ()) { view.session.pause() }
}
