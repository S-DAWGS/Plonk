# macOS app icon

The Mac package uses `assets/plonk-app-icon.png`. This is the native Plonk rendering of `examples/logo/plonk-logo.cadscene` with the Drafting style preset. The mask adds the transparent macOS margin and rounded corners. The clay card, part, and guides all come from the native render.

To regenerate on an Apple silicon Mac from the repository root, run:

```sh
mkdir -p target/icon-render
PLONK_RENDER_OUT="$PWD/target/icon-render" cargo test --locked -p cad-view \
  render_studio::tests::renders_natively_with_and_without_guides -- --exact --ignored
python3 scripts/mask-render-icon.py \
  target/icon-render/drafting-square.png assets/plonk-app-icon.png
sh scripts/package-macos.sh
```

The Metal render test also writes `target/icon-render/clean-square.png` with the same camera and without guides. The older block icon remains available in `assets/icon.png`. The mask uses Python’s standard library. Packaging converts the checked-in PNG to an ICNS with the macOS tools `sips` and `iconutil`.
