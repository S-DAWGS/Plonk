import Foundation

/// Run on macOS with swiftc alongside Sources/ScanExport.swift.
@main
struct ExportCheck {
    static func main() throws {
        let directory = try ScanExport.directory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let mesh = ScanMesh(vertices: [
            SIMD3(-0.041, 0.120, 0.025),
            SIMD3(0.041, 0.120, 0.025),
            SIMD3(0.041, 0.138, -0.025),
        ], triangles: [SIMD3(0, 1, 2)])
        let urls = try ScanExport.write(mesh, mode: "synthetic", device: "fixture", to: directory)
        let contents = try String(contentsOf: urls[0], encoding: .utf8)
        let points = contents.split(separator: "\n")
            .filter { $0.hasPrefix("v ") }
            .map { $0.split(separator: " ").dropFirst().compactMap { Float($0) } }
        let expected: [[Float]] = [[-41, -25, 0], [41, -25, 0], [41, 25, 18]]
        precondition(points.count == expected.count)
        for (point, want) in zip(points, expected) {
            precondition(point.count == 3)
            precondition(zip(point, want).allSatisfy { abs($0 - $1) < 0.001 })
        }
        precondition(contents.contains("f 1 2 3"))
        let data = try Data(contentsOf: urls[1])
        let sidecar = try JSONSerialization.jsonObject(with: data) as? [String: Any]
        precondition(sidecar?["device"] as? String == "fixture")
        precondition(sidecar?["units"] as? String == "mm")
        precondition(sidecar?["up_axis"] as? String == "Z")
        let size = sidecar?["size_mm"] as? [Float] ?? []
        precondition(size.count == 3 && zip(size, [82, 50, 18]).allSatisfy { abs($0 - $1) < 0.001 })
        print("OBJ and JSON agree on an 82 × 50 × 18 mm Z-up scan")
    }
}
