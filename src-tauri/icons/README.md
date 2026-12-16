# App icons

`icon.svg` is the canonical artwork. Regenerate every shipped icon format from
the repository root with:

```sh
pnpm icons:generate
```

Tauri also generates mobile and Windows Store icons locally; those extra
platform assets are ignored by Git.
