# Why Plonk is written in Rust

A desktop CAD app has to do three things every second it's open: draw a 3D scene smoothly, run heavy maths without freezing, and never lose or corrupt your work. Plonk's core is in Rust because Rust is the one language that gives all three without trading one away. It's fast like C++, it catches memory and threading mistakes before the app is built, and it runs on more than one platform.

This page compares Rust with the other realistic choices, points to the Plonk code where the choice pays off, and is honest about the costs.

## The other options

| Language | Fast enough for CAD? | Memory mistakes caught before running? | Thread mistakes caught before running? | Why not for Plonk's core |
|---|---|---|---|---|
| **Rust** | Yes | Yes | Yes | The choice. The costs are listed at the end. |
| **C++** | Yes | No | No | Open CASCADE's own language, so there's no bridge. But one freed-too-early shape or race between threads crashes the app, and nothing warns you first. |
| **Swift** | Yes | Mostly | Yes (Swift 6) | Very close behind. Its apps and UI are tied to Apple, and Windows is on the roadmap. Its automatic memory counting can also leak objects that refer to each other. |
| **Python** | Only inside NumPy or C extensions | Mostly | No | Plain loops are many times slower. Only one thread runs Python at a time (the GIL). Mistakes show up when you run the code, not before. |
| **TypeScript (Electron)** | Partly | Mostly | No | Each app ships a whole Chrome browser (100 MB+). Open CASCADE runs through WebAssembly, and garbage collection can pause drawing. |
| **Go** | Yes | Mostly | No (detected at runtime) | Calling C++ is slow and clumsy, desktop UI libraries are thin, and garbage collection still pauses. |
| **C# / Java** | Yes | Mostly | No | They need a runtime installed or bundled, have garbage-collection pauses, and feel less native on the Mac. |

"Mostly" means the language manages memory for you, but leaks, null values and crashes inside C/C++ extensions can still get through.

## Where Plonk uses it

### Open CASCADE shapes clean up after themselves

[`cad-occt/src/lib.rs`](../crates/cad-occt/src/lib.rs)

```rust
/// An exact Open CASCADE shape. Dropping it releases the C++ handle.
pub struct Solid(UniquePtr<bridge::TopoDS_Shape>);
```

Every exact shape has exactly one owner. When that owner is finished with it, Rust frees the C++ memory immediately, and the compiler won't let any code use the shape after that.

- **C++:** you'd manage this yourself, or with smart pointers you have to remember to use. A use-after-free still compiles.
- **Python, TypeScript, Go, C#, Java:** a shape is freed once nothing refers to it. A forgotten reference in an undo list or cache quietly keeps large shapes in memory.

### The wind tunnel runs beside the app, not inside it

[`cad-view/src/wind.rs`](../crates/cad-view/src/wind.rs)

The airflow solver runs on its own thread so the viewport keeps moving. Before it starts, Plonk copies each part's triangles into plain points and *moves* them to the solver thread. That isn't a style choice: Open CASCADE shapes aren't marked safe to share between threads, so the compiler refuses to send them. The safe design is the only one that builds.

If anyone is wondering why I added a win tunnel thing, I just thought it would be cool and I let LLM to take care of the logic part, do not rely on it heavily as it may be inconsistent/accurate. But eventually I will polish it and make it a fully functioning accurate simulation, for now it's just a "oh air goes woosh this side :)".

- **C++ / Go / C# / Java:** sharing the shapes would compile, and a rare crash would show up later on someone else's Mac.
- **Python:** the solver would need rewriting in NumPy to be fast. Because of the GIL, a second thread wouldn't run Python code alongside the app anyway.
- **TypeScript:** a Web Worker can only exchange copied messages. That's safe, but you'd write all the copying yourself.
- **Swift 6:** this is the one language that would also catch it at build time.

### Closing a panel stops its work

[`cad-view/src/wind.rs`](../crates/cad-view/src/wind.rs), and the same pattern in [`heat_field.rs`](../crates/cad-view/src/heat_field.rs) and [`print.rs`](../crates/cad-view/src/print.rs)

```rust
impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.store(true, Relaxed);
    }
}
```

When you close the panel or start a new run, the old job is dropped, and dropping it tells its thread to stop. No forgotten simulation keeps your fans spinning.

The same idea keeps other things tidy:

- Temporary folders delete themselves ([`scratch.rs`](../crates/cad-view/src/scratch.rs)).
- The autosave lock is released when its `Lease` goes away, so two copies of Plonk can't fight over one backup ([`recovery.rs`](../crates/cad-view/src/recovery.rs)).

C++ and Swift can do this too. In garbage-collected languages, cleanup runs at an unknown time, so you'd use `with`, `try/finally`, `defer` or `using` blocks, and they only help where someone remembered to write them.

### Smooth drawing, and a path to Windows

The viewport draws through the GPU every frame with [wgpu](https://wgpu.rs/). The window comes from [winit](https://github.com/rust-windowing/winit) and the panels from [egui](https://github.com/emilk/egui). With no garbage collector, nothing pauses a frame while you orbit a part, and all three libraries also run on Windows. A Swift and AppKit app would have to be rewritten to leave the Mac.

## Every language where it fits best

Plonk isn't Rust-only. Each part uses whatever suits its job:

| Language | Where | Why there |
|---|---|---|
| **Rust** | [`crates/`](../crates), the whole app | Speed, safety and threads |
| **C++** | [`cad-occt/native/occt.cpp`](../crates/cad-occt/native/occt.cpp) | A thin bridge to Open CASCADE, which is written in C++ |
| **Objective-C** | [`cad-view/src/mac_menu.m`](../crates/cad-view/src/mac_menu.m) | The Mac menu bar speaks AppKit natively |
| **C** | [`cad-view/src/memory_macos.c`](../crates/cad-view/src/memory_macos.c) | One small call to macOS for memory statistics |
| **Swift** | [`apps/ios-scan/`](../apps/ios-scan) | The iPhone scanning app, where Apple's own tools are best |
| **Python** | [`scripts/`](../scripts), [`probes/`](../probes) | Icon builds and one-off experiments, where quick edits matter more than speed |

That's the split: **Rust for the app people rely on, and other languages at the edges where they're native or quicker to write.**

## The honest costs

- **Slower to start.** The compiler rejects code until ownership is clear, which feels strict while you're learning.
- **Longer builds.** A first build compiles Open CASCADE from source, which takes 30 minutes or more.
- **A bridge to C++.** Calling Open CASCADE from Rust needs a translation layer (`cxx`). A few small `unsafe` blocks sit at that edge and at the macOS menu code, and nowhere in the modelling logic.
- **A smaller pool of developers** than C++, Python or TypeScript, so fewer people can contribute straight away.
