import RealityKit
import SwiftUI

@MainActor
final class ObjectScan: ObservableObject {
    let session = ObjectCaptureSession()
    private var directory: URL?
    private var images: URL?
    @Published var progress: Double?
    @Published var error: String?
    private var rebuilding = false

    func run() async -> [URL]? {
        do {
            let directory = try ScanExport.directory()
            self.directory = directory
            let images = directory.appendingPathComponent("Photos", isDirectory: true)
            self.images = images
            try FileManager.default.createDirectory(at: images, withIntermediateDirectories: true)
            defer { try? FileManager.default.removeItem(at: images) }
            session.start(imagesDirectory: images)
            for await state in session.stateUpdates {
                switch state {
                case .completed: return try await reconstruct()
                case .failed(let error): throw error
                default: break
                }
            }
        } catch is CancellationError {
            return nil
        } catch {
            self.error = error.localizedDescription
        }
        return nil
    }

    private func reconstruct() async throws -> [URL] {
        guard !rebuilding, let directory, let images else { throw ScanError.noModel }
        rebuilding = true
        progress = 0
        let device = ScanExport.hardware
        return try await withThrowingTaskGroup(of: [URL].self) { group in
            group.addTask { [updates = self] in
                let usdz = directory.appendingPathComponent("Reconstructed.usdz")
                defer { try? FileManager.default.removeItem(at: usdz) }
                let job = try PhotogrammetrySession(input: images)
                return try await withTaskCancellationHandler {
                    try job.process(requests: [.modelFile(url: usdz, detail: .reduced)])
                    for try await event in job.outputs {
                        switch event {
                        case .requestProgress(_, let fraction):
                            await updates.updateProgress(fraction)
                        case .requestError(_, let failure):
                            throw failure
                        case .processingComplete:
                            let mesh = try ScanMesh.readUSDZ(usdz)
                            return try ScanExport.write(mesh, mode: "object", device: device, to: directory)
                        default: break
                        }
                    }
                    throw ScanError.noModel
                } onCancel: {
                    job.cancel()
                }
            }
            guard let files = try await group.next() else { throw ScanError.noModel }
            return files
        }
    }

    private func updateProgress(_ fraction: Double) { progress = fraction }
}
