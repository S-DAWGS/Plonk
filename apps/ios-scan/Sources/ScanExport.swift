import Foundation
import ModelIO
import simd
import Darwin

enum ScanError: LocalizedError {
    case emptyMesh, badMesh, noModel
    var errorDescription: String? {
        switch self {
        case .emptyMesh: "No surface was captured. Keep moving slowly around the subject."
        case .badMesh: "The captured surface contains invalid points or faces."
        case .noModel: "Object Capture finished without a model."
        }
    }
}

struct ScanMesh {
    var vertices: [SIMD3<Float>] = []
    var triangles: [SIMD3<UInt32>] = []

    mutating func append(_ other: Self) {
        let start = UInt32(vertices.count)
        vertices.append(contentsOf: other.vertices)
        triangles.append(contentsOf: other.triangles.map { $0 &+ SIMD3(repeating: start) })
    }

    static func readUSDZ(_ url: URL) throws -> Self {
        let asset = MDLAsset(url: url)
        var result = Self()
        func visit(_ node: MDLObject, parent: simd_float4x4) {
            let matrix = parent * (node.transform?.matrix ?? matrix_identity_float4x4)
            if let mesh = node as? MDLMesh,
               let positions = mesh.vertexAttributeData(forAttributeNamed: MDLVertexAttributePosition, as: .float3) {
                var part = Self()
                for i in 0..<mesh.vertexCount {
                    let raw = positions.dataStart + i * positions.stride
                    let p = SIMD4(
                        raw.loadUnaligned(as: Float.self),
                        raw.loadUnaligned(fromByteOffset: 4, as: Float.self),
                        raw.loadUnaligned(fromByteOffset: 8, as: Float.self), 1
                    )
                    let q = matrix * p
                    part.vertices.append(SIMD3(q.x, q.y, q.z))
                }
                for submesh in mesh.submeshes as? [MDLSubmesh] ?? [] where submesh.geometryType == .triangles {
                    let buffer = submesh.indexBuffer(asIndexType: .uInt32)
                    let map = buffer.map()
                    for i in stride(from: 0, to: submesh.indexCount - submesh.indexCount % 3, by: 3) {
                        let a = map.bytes.loadUnaligned(fromByteOffset: i * 4, as: UInt32.self)
                        let b = map.bytes.loadUnaligned(fromByteOffset: (i + 1) * 4, as: UInt32.self)
                        let c = map.bytes.loadUnaligned(fromByteOffset: (i + 2) * 4, as: UInt32.self)
                        part.triangles.append(SIMD3(a, b, c))
                    }
                }
                result.append(part)
            }
            node.children.objects.forEach { visit($0, parent: matrix) }
        }
        for i in 0..<asset.count { visit(asset.object(at: i), parent: matrix_identity_float4x4) }
        guard !result.vertices.isEmpty, !result.triangles.isEmpty else { throw ScanError.emptyMesh }
        return result
    }
}

enum ScanExport {
    private struct Metadata: Encodable {
        let version = 1
        let units = "mm"
        let up_axis = "Z"
        let origin = "bottom centre"
        let size_mm: [Float]
        let device: String
        let mode: String
    }

    static func directory() throws -> URL {
        let url = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        return url
    }

    static func write(_ mesh: ScanMesh, mode: String, device: String, to directory: URL) throws -> [URL] {
        guard !mesh.vertices.isEmpty, !mesh.triangles.isEmpty else { throw ScanError.emptyMesh }
        // ARKit and Object Capture world geometry use metres and Y up.
        let points = mesh.vertices.map { SIMD3($0.x, -$0.z, $0.y) * 1_000 }
        var low = SIMD3<Float>(repeating: .infinity)
        var high = -low
        for p in points {
            guard p.x.isFinite, p.y.isFinite, p.z.isFinite else { throw ScanError.badMesh }
            low = simd_min(low, p)
            high = simd_max(high, p)
        }
        let size = high - low
        let origin = SIMD3(low.x + size.x / 2, low.y + size.y / 2, low.z)
        let obj = directory.appendingPathComponent("Plonk Scan.obj")
        let json = directory.appendingPathComponent("Plonk Scan.json")
        let scratch = directory.appendingPathComponent("mesh.partial")
        FileManager.default.createFile(atPath: scratch.path, contents: nil)
        let output = try FileHandle(forWritingTo: scratch)
        defer { try? output.close(); try? FileManager.default.removeItem(at: scratch) }
        var chunk = "# Plonk scanner | millimetres | Z up | bottom-centred\n"
        func writeLine(_ line: String) throws {
            chunk += line
            if chunk.utf8.count >= 64_000 {
                try output.write(contentsOf: Data(chunk.utf8))
                chunk.removeAll(keepingCapacity: true)
            }
        }
        for p in points {
            let q = p - origin
            try writeLine("v \(q.x) \(q.y) \(q.z)\n")
        }
        for t in mesh.triangles {
            guard Int(t.x) < points.count, Int(t.y) < points.count, Int(t.z) < points.count else {
                throw ScanError.badMesh
            }
            try writeLine("f \(t.x + 1) \(t.y + 1) \(t.z + 1)\n")
        }
        try output.write(contentsOf: Data(chunk.utf8))
        try output.close()
        try FileManager.default.moveItem(at: scratch, to: obj)
        let metadata = Metadata(size_mm: [size.x, size.y, size.z], device: device, mode: mode)
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
        try encoder.encode(metadata).write(to: json, options: .atomic)
        return [obj, json]
    }

    /// Hardware identifier avoids exporting the user's personal device name.
    static var hardware: String {
        var info = utsname()
        uname(&info)
        return withUnsafeBytes(of: &info.machine) { bytes in
            String(decoding: bytes.prefix(while: { $0 != 0 }), as: UTF8.self)
        }
    }
}
