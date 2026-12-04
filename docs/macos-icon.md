# macOS app icon

The Mac package uses `assets/plonk-app-icon.png`. The charcoal P is
the original Plonk logo solid, rendered by Plonk's Export Render pipeline
on a transparent background. The clay tile, beveled rim, drafting grid,
and drop shadow are composed separately around that unchanged part render.
The rendered layer is resampled to fit the tile, not traced or redrawn.

To regenerate on an Apple silicon Mac from the repository root:

```sh
mkdir -p target/hybrid-icon
PLONK_RENDER_OUT="$PWD/target/hybrid-icon" cargo test --release --locked -p cad-view \
  render_studio::tests::renders_the_native_icon_part -- --exact --ignored
swift scripts/compose-drafted-clay-icon.swift \
  target/hybrid-icon/native-p.png assets/plonk-app-icon.png
sh scripts/package-macos.sh
```

The checked-in PNG has a transparent macOS margin. Packaging converts it
to ICNS using `sips` and `iconutil`, and signs the app. The original
illustrated badge and the earlier all-native render remain in Git history.
