# CasCADe 0.8.4

**Model** opens the floating tool shelf. Fillet and Chamfer sit together with different edge profiles. Hover for shortcuts. At narrower widths the shelf uses icons and moves secondary tools into **More**. Choose **View → Reduce transparency** for opaque floating controls during the session.

**Simulate** puts Play, Pause, Replay and the time scrubber below the viewport for airflow and rolling motion. The Stress inspector opens **Results** after a successful solve. It puts the stress map controls, legend and **Probe surface** together.

## Mac verification

At the default 1000 × 680 logical size, I opened Fillet and Chamfer from the shelf, scrubbed a one-second airflow preview, scrubbed a rolling replay to 0.58 s and probed a stress result. The signed build passed 116 workspace tests, formatting and Clippy.

The orbit benchmark used the same drilled-block scene, camera increments and 2000 × 1360 Retina render size for both builds. Each run recorded 120 redraws after 15 warm-up frames. Times cover the app redraw callback through presentation submission and include time waiting to acquire a surface frame. They vary with display pacing and system load.

| Build | Median redraw | 95th percentile |
| --- | ---: | ---: |
| 0.8.3 | 11.88 ms | 17.30 ms |
| 0.8.4 | 8.05 ms | 16.12 ms |

The glass effect uses translucent egui surfaces composited over the wgpu viewport, with edge highlights and soft shadows. It uses alpha blending without a backdrop blur pass. The File menu and command palette retain their existing command entry points.
