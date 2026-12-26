# sunbird-plugins

[Sunbird](https://github.com/sunbird-tools/sunbird) ports of BetterDiscord plugins.

| Plugin | What it does | Platforms | Ported from | License |
|---|---|---|---|---|
| `bgvideo` | A looping video or image behind Discord's window | macOS arm64 | [BgVideo](https://github.com/Fokiiiiiii/BgVideo) | MIT |
| `translator` | Translates incoming and outgoing messages | all | [Translator](https://github.com/mwittrien/BetterDiscordAddons) by DevilBro | GPL-2.0 |
| `image-utilities` | Copy, open and reverse search images, avatars, server icons and banners | all | [ImageUtilities](https://github.com/mwittrien/BetterDiscordAddons) by DevilBro | GPL-2.0 |
| `whoreacted` | Who reacted, under each message; click a line for their avatars | all | [WhoReacted](https://github.com/jaimeadf/BetterDiscordPlugins) by jaimeadf | MIT |

Each folder carries its own `LICENSE`. Where a port differs from the original, the top of its
`src/lib.rs` says how.

## BgVideo runs native code

`bgvideo/native` is a library Sunbird loads only after you accept its warning. Discord clears
every frame to opaque black, which would hide the video, so while a background shows the
library rewrites the two instructions that choose that clear, and puts them back when it stops.
If a Discord build doesn't match, nothing is patched and the background stays hidden.

## Building

```sh
WASM_OPT=wasm-opt plugin-pack bgvideo translator image-utilities whoreacted --out dist
```

Tags `v*` build and release through CI.
