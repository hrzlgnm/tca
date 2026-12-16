# App icons

`icon.svg` is the canonical artwork. Regenerate every shipped icon format from
the repository root with:

```sh
pnpm icons:generate
```

The generator requires ImageMagick (`magick`) and Python 3.9 or newer. Run
`pnpm icons:check` to validate the SVG, all embedded resolutions and the
README reference before committing regenerated files.
