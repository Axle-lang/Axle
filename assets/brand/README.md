# Axle brand assets

```
brand/
├── logo/
│   ├── axle-logo.svg            classic mark, orange tile
│   ├── axle-logo.png            512 px, transparent corners
│   ├── axle-logo-dark.svg       classic mark on the dark tile
│   ├── axle-logo-dark.png
│   ├── axle-logo-katana.svg     the mark with three blade cuts, orange tile
│   ├── axle-logo-katana.png
│   ├── axle-logo-katana-dark.svg
│   └── axle-logo-katana-dark.png
└── social/
    ├── axle-social.html         source of the preview image
    └── axle-social.png          1280×640 GitHub social preview (katana mark)
```

The classic mark is the one the site favicons and small sizes use. The katana
mark is the identity variant for large surfaces: the cuts close up below about
48 px.

## Mark

A solid A inside a wheel. The A is one path (`viewBox` 256, apex at 128,52,
feet at y = 204); the wheel is a ring of radius 86 centred on 128,132.

| Token | Value |
|---|---|
| Tile gradient | `#ff8a4c` to `#f23a00` |
| Dark tile | `#0f1217` |
| Ring, light tile | white at 34 % |
| Ring, dark tile | `#ff6a33` at 38 % |

## Rebuilding the PNGs

The PNGs are screenshots of the SVGs taken by headless Chrome, so the
transparent corners survive:

```bash
chrome --headless=new --hide-scrollbars --default-background-color=00000000 \
  --force-device-scale-factor=1 --window-size=512,512 \
  --screenshot=logo/axle-logo.png file:///<abs>/logo-page.html
```

where the page holds the SVG as a 512 × 512 image. The social preview is the
same command with `--window-size=1280,640` on `social/axle-social.html`.
