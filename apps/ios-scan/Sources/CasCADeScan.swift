import ARKit
import AVFoundation
import RealityKit
import SwiftUI

@main
struct CasCADeScan: App {
    var body: some SwiftUI.Scene {
        WindowGroup { ScanHome() }
    }
}

private enum ScanMode: String, Hashable {
    case object = "Object"
    case surface = "Room or surface"
    case measure = "Quick measure"
}

@MainActor
private final class Navigation: ObservableObject {
    @Published var path: [ScanMode] = []
    @Published var cameraDenied = false
}

private struct ScanHome: View {
    @StateObject private var navigation = Navigation()
    private let lidar = ARWorldTrackingConfiguration.supportsSceneReconstruction(.mesh)

    var body: some View {
        NavigationStack(path: $navigation.path) {
            ScrollView {
                VStack(alignment: .leading, spacing: 22) {
                    Image(systemName: "viewfinder")
                        .font(.system(size: 55, weight: .light))
                        .foregroundStyle(.mint)
                        .accessibilityHidden(true)
                    Text("Scan with Plonk").font(.largeTitle.bold())
                    Text("Capture a reference for your next enclosure.").foregroundStyle(.secondary)
                    Spacer(minLength: 32)
                    card(.object, "cube.transparent", "Walk around a small object.",
                         enabled: lidar && ObjectCaptureSession.isSupported && PhotogrammetrySession.isSupported)
                    card(.surface, "room", "Scan a room, wall or fixed surface.", enabled: lidar)
                    card(.measure, "ruler", "Tap two points for a distance in mm.", enabled: lidar)
                    if !lidar {
                        Label("Scanning requires a LiDAR-equipped iPhone or iPad Pro.", systemImage: "info.circle")
                            .font(.footnote).foregroundStyle(.secondary)
                    }
                }.padding(24)
            }
            .navigationDestination(for: ScanMode.self) { mode in
                switch mode {
                case .object: ObjectScreen()
                case .surface: SurfaceScreen(mode: .surface)
                case .measure: SurfaceScreen(mode: .measure)
                }
            }
            .alert("Allow camera access", isPresented: $navigation.cameraDenied) {
                Button("Open Settings") {
                    if let url = URL(string: UIApplication.openSettingsURLString) {
                        UIApplication.shared.open(url)
                    }
                }
                Button("Cancel", role: .cancel) {}
            } message: {
                Text("Plonk Scan uses the camera and LiDAR to capture surfaces.")
            }
        }.tint(.mint)
    }

    private func card(_ mode: ScanMode, _ icon: String, _ description: String, enabled: Bool) -> some View {
        Button {
            Task {
                if await AVCaptureDevice.requestAccess(for: .video) { navigation.path.append(mode) }
                else { navigation.cameraDenied = true }
            }
        } label: {
            HStack(spacing: 16) {
                Image(systemName: icon)
                    .font(.title2)
                    .frame(width: 42, height: 42)
                    .foregroundStyle(.mint)
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 4) {
                    Text(mode.rawValue).font(.headline).foregroundStyle(.primary)
                    Text(description).font(.subheadline).foregroundStyle(.secondary)
                }
                Spacer()
                Image(systemName: "chevron.right").foregroundStyle(.tertiary).accessibilityHidden(true)
            }
            .padding(16)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 22))
        }.buttonStyle(.plain).disabled(!enabled).opacity(enabled ? 1 : 0.5)
    }
}

@MainActor
private final class ShareState: ObservableObject {
    @Published var files: [URL]?
    @Published var sharing = false
    @Published var busy = false
    @Published var error: String?
}

private struct SurfaceScreen: View {
    let mode: RoomScan.Mode
    @StateObject private var scan = RoomScan()
    @StateObject private var share = ShareState()
    @Environment(\.scenePhase) private var phase

    var body: some View {
        CameraSurface(state: scan, mode: mode)
            .ignoresSafeArea(edges: .bottom)
            .safeAreaInset(edge: .bottom) {
                VStack(spacing: 14) {
                    Text(scan.hint).foregroundStyle(.secondary).multilineTextAlignment(.center)
                    if mode == .measure {
                        if let distance = scan.distance {
                            Text("\(distance, format: .number.precision(.fractionLength(1))) mm")
                                .font(.system(.largeTitle, design: .rounded).weight(.semibold))
                                .monospacedDigit()
                                .accessibilityLabel("Distance \(distance, format: .number.precision(.fractionLength(1))) millimetres")
                            Text("LiDAR estimate").font(.caption).foregroundStyle(.secondary)
                        }
                        Button("Reset measurement") { scan.reset() }.modifier(LargeButton())
                    } else {
                        if let error = share.error { Text(error).foregroundStyle(.red) }
                        Button(share.busy ? "Exporting…" : "Export scan") { export() }
                            .modifier(LargeButton())
                            .disabled(share.busy || !scan.canSave)
                    }
                }.padding(20).frame(maxWidth: .infinity).background(.regularMaterial)
            }
            .navigationTitle(mode == .surface ? "Room or surface" : "Quick measure")
            .navigationBarTitleDisplayMode(.inline)
            .task {
                while !Task.isCancelled {
                    if phase == .active { scan.update() }
                    do { try await Task.sleep(for: .milliseconds(300)) } catch { return }
                }
            }
            .sheet(isPresented: $share.sharing) {
                if let files = share.files { ShareSheet(files: files) }
            }
    }

    private func export() {
        share.busy = true
        share.error = nil
        Task {
            defer { share.busy = false }
            do {
                let snapshot = try scan.snapshot()
                let device = ScanExport.hardware
                share.files = try await Task.detached(priority: .userInitiated) {
                    try ScanExport.write(snapshot, mode: "surface", device: device, to: ScanExport.directory())
                }.value
                share.sharing = true
            } catch {
                share.error = error.localizedDescription
            }
        }
    }
}

private struct ObjectScreen: View {
    @StateObject private var scan = ObjectScan()
    @StateObject private var share = ShareState()

    var body: some View {
        VStack(spacing: 0) {
            if let files = share.files {
                ContentUnavailableView("Scan ready", systemImage: "checkmark.circle", description: Text("Share the OBJ and JSON together."))
                Button("Share scan") { share.sharing = true }.modifier(LargeButton()).padding(20)
                    .sheet(isPresented: $share.sharing) { ShareSheet(files: files) }
            } else if let error = scan.error {
                ContentUnavailableView("Capture stopped", systemImage: "exclamationmark.circle", description: Text(error))
            } else if let progress = scan.progress {
                Spacer()
                ProgressView("Reconstructing object…", value: progress).padding(24)
                Spacer()
            } else {
                ObjectCaptureView(session: scan.session)
                    .safeAreaInset(edge: .bottom) {
                        VStack(spacing: 12) {
                            switch scan.session.state {
                            case .ready:
                                Text("Point the camera at your object.").foregroundStyle(.secondary)
                                Button("Detect object") { _ = scan.session.startDetecting() }.modifier(LargeButton())
                            case .detecting:
                                Text("Adjust the box so it fits the object.").foregroundStyle(.secondary)
                                Button("Start scanning") { scan.session.startCapturing() }.modifier(LargeButton())
                            case .capturing:
                                Text("Move slowly around the object.").foregroundStyle(.secondary)
                                Button("Finish and build scan") { scan.session.finish() }
                                    .modifier(LargeButton())
                                    .disabled(!scan.session.userCompletedScanPass)
                            case .finishing:
                                ProgressView("Finishing capture…")
                            default:
                                ProgressView("Preparing camera…")
                            }
                        }.padding(20).frame(maxWidth: .infinity).background(.regularMaterial)
                    }
            }
        }
        .navigationTitle("Object")
        .navigationBarTitleDisplayMode(.inline)
        .task { share.files = await scan.run() }
        .onDisappear {
            switch scan.session.state {
            case .completed, .failed: break
            default: scan.session.cancel()
            }
        }
    }
}

private struct LargeButton: ViewModifier {
    func body(content: Content) -> some View {
        content.controlSize(.large).buttonStyle(.borderedProminent)
    }
}

private struct ShareSheet: UIViewControllerRepresentable {
    let files: [URL]
    func makeUIViewController(context: Context) -> UIActivityViewController {
        UIActivityViewController(activityItems: files, applicationActivities: nil)
    }
    func updateUIViewController(_ controller: UIActivityViewController, context: Context) {}
}
