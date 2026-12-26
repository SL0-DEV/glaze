# Third-party notices

Glaze includes software and content made by others. Each item keeps its own licence, which this
file and the files it points to reproduce. Glaze's own code is under the MIT licence in
[LICENSE](LICENSE).

| What | Licences | Full notices |
|---|---|---|
| 347 Rust crates in the programs and bundled plugins | Permissive only: MIT, Apache-2.0, BSD, ISC, Zlib, Unicode-3.0, CC0-1.0, CDLA-Permissive-2.0 | [THIRD-PARTY-NOTICES-crates.md](THIRD-PARTY-NOTICES-crates.md) |
| Vendored code: liquid-rust (as stillkit-glass), accesskit_windows | MIT OR Apache-2.0 | [below](#vendored-code), and in the crates file |
| Lucide icons | ISC | [below](#icons-and-fonts) |
| T3 Code provider marks (`assets/providers/`) | MIT (T3 Tools Inc.) | [below](#icons-and-fonts), [assets/providers/CREDITS.md](assets/providers/CREDITS.md) |
| Bundled wallpapers (`themes/`) | CC BY 4.0, CC BY 3.0, MIT, NASA media; **8 themes are CC BY-NC-SA 3.0** | [themes/CREDITS.md](themes/CREDITS.md), [themes/catalog.json](themes/catalog.json), [themes/licenses/](themes/licenses/) |
| Wallpaper effects (`effects/`) | Glaze originals; **`rain` is CC BY-NC-SA 3.0**; preview photos CC BY 3.0, CC BY 4.0, NASA | `effects/<name>/CREDITS.txt` |
| Microsoft Visual C++ runtime DLLs, if included | Microsoft's Visual Studio Distributable Code terms | [below](#microsoft-visual-c-runtime) |

## Rust crates

[THIRD-PARTY-NOTICES-crates.md](THIRD-PARTY-NOTICES-crates.md) lists every crate compiled into the
shipped programs, `glaze_app_styler.dll` and the bundled plugins. For each crate it gives the version
and licence, followed by the full licence texts. `bun scripts/release/notices.ts` writes it from the
lockfiles with cargo-about; run it again after adding a dependency. Build-only and test-only
dependencies are left out.

Every crate is under a permissive licence. None is GPL, LGPL, AGPL or MPL. Notable ones:

- **wasmtime** and the Cranelift crates (plugin runtime): Apache-2.0 WITH LLVM-exception.
- **wgpu** and **naga** (the engine): MIT OR Apache-2.0.
- **ring** (TLS): Apache-2.0 AND ISC. **rustls**: Apache-2.0 OR ISC OR MIT.
- **webpki-roots** (Mozilla's CA list as data): CDLA-Permissive-2.0.
- **unicode-ident** and the ICU4X crates (`icu_*`, `zerovec` and related): Unicode-3.0. **encoding_rs**: (Apache-2.0 OR MIT) AND BSD-3-Clause.
- **notify** (file watching): CC0-1.0.
- **anthropic** (the assistant's client library): Apache-2.0.
- **stillkit**, Glaze's UI library ([Snowy7/stillkit](https://github.com/Snowy7/stillkit)), is a
  separate public project under MIT.

## Vendored code

- **liquid-rust** by al1h3n ([upstream](https://github.com/al1h3n/liquid-rust), crate version
  0.2.5): MIT OR Apache-2.0. It is carried in stillkit as `stillkit-glass` with both licence texts
  (`LICENSE-MIT`, `LICENSE-APACHE`) and a list of local changes (`UPSTREAM-CHANGES.md`). Changes
  are marked in the source. It draws the Liquid Glass. Its shader uses Inigo Quilez's quadratic smooth
  minimum, as upstream does.
- **accesskit_windows** 0.35 by the AccessKit authors ([upstream](https://github.com/AccessKit/accesskit)):
  MIT OR Apache-2.0. It is vendored in stillkit at `crates/stillkit/vendor/accesskit_windows`, with
  both licence texts and the upstream README kept. It provides UI Automation (screen-reader) support.

Both licence texts for each are reproduced in the crates file.

- **RePKG** by notscuffed ([upstream](https://github.com/notscuffed/repkg)): MIT. `crates/workshop`
  reads Wallpaper Engine's `.pkg` and `.tex` files in the layout RePKG's source describes. Licence:

  ```text
  MIT License

  Copyright (c) 2019 notscuffed

  Permission is hereby granted, free of charge, to any person obtaining a copy
  of this software and associated documentation files (the "Software"), to deal
  in the Software without restriction, including without limitation the rights
  to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
  copies of the Software, and to permit persons to whom the Software is
  furnished to do so, subject to the following conditions:

  The above copyright notice and this permission notice shall be included in all
  copies or substantial portions of the Software.

  THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
  IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
  FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
  AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
  LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
  OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
  SOFTWARE.
  ```

- **PawShell** by tonyozr ([upstream](https://github.com/tonyozr/PawShell)): MIT. How `crates/logon` starts
  Windows' support for Store apps without Explorer, and how it draws in the layers above ordinary windows,
  is learned from its source. Licence:

  ```text
  MIT License

  Copyright (c) 2026 tonyozr

  Permission is hereby granted, free of charge, to any person obtaining a copy
  of this software and associated documentation files (the "Software"), to deal
  in the Software without restriction, including without limitation the rights
  to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
  copies of the Software, and to permit persons to whom the Software is
  furnished to do so, subject to the following conditions:

  The above copyright notice and this permission notice shall be included in all
  copies or substantial portions of the Software.

  THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
  IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
  FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
  AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
  LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
  OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
  SOFTWARE.
  ```

- **EarTrumpet** by the File-New-Project authors ([upstream](https://github.com/File-New-Project/EarTrumpet)):
  MIT. How `crates/settings` gives one program its own speakers or microphone through Windows' undocumented
  audio policy interface is learned from its source. Licence:

  ```text
  The MIT License (MIT)

  Copyright (c) 2015

  Permission is hereby granted, free of charge, to any person obtaining a copy
  of this software and associated documentation files (the "Software"), to deal
  in the Software without restriction, including without limitation the rights
  to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
  copies of the Software, and to permit persons to whom the Software is
  furnished to do so, subject to the following conditions:

  The above copyright notice and this permission notice shall be included in all
  copies or substantial portions of the Software.

  THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
  IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
  FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
  AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
  LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
  OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
  SOFTWARE.
  ```

Wallpaper Engine is a trademark of its owner. Glaze is not affiliated with or endorsed by it, and
includes nothing of it or of its Workshop.

## Icons and fonts

- **Lucide** icons ([lucide.dev](https://lucide.dev)) are built into the UI library. Licence:

  ```text
  ISC License

  Copyright (c) for portions of Lucide are held by Cole Bemis 2013-2022 as part of Feather (MIT). All other copyright (c) for Lucide are held by Lucide Contributors 2022.

  Permission to use, copy, modify, and/or distribute this software for any
  purpose with or without fee is hereby granted, provided that the above
  copyright notice and this permission notice appear in all copies.

  THE SOFTWARE IS PROVIDED "AS IS" AND THE AUTHOR DISCLAIMS ALL WARRANTIES
  WITH REGARD TO THIS SOFTWARE INCLUDING ALL IMPLIED WARRANTIES OF
  MERCHANTABILITY AND FITNESS. IN NO EVENT SHALL THE AUTHOR BE LIABLE FOR
  ANY SPECIAL, DIRECT, INDIRECT, OR CONSEQUENTIAL DAMAGES OR ANY DAMAGES
  WHATSOEVER RESULTING FROM LOSS OF USE, DATA OR PROFITS, WHETHER IN AN
  ACTION OF CONTRACT, NEGLIGENCE OR OTHER TORTIOUS ACTION, ARISING OUT OF
  OR IN CONNECTION WITH THE USE OR PERFORMANCE OF THIS SOFTWARE.
  ```

- **T3 Code provider marks** (`assets/providers/`) — static vector and PNG marks for Codex
  (OpenAI), Claude, Antigravity, Grok, OpenCode, Cursor, Pi, fx, Kiro and Muse Code — are
  extracted from the MIT-licensed **T3 Code** source tree (commit
  `83a3674ffd84ffb33de768210c806cb1ac53fd80`: `apps/web/src/components/Icons.tsx` and
  `packages/provider-{grok,kiro,opencode,cursor,pi,fx,muse}/src/client.ts`; see
  [assets/providers/CREDITS.md](assets/providers/CREDITS.md)). Provider names and marks remain
  trademarks of their respective owners; Glaze uses them only to identify user-configured T3 Code
  providers and is not affiliated with or endorsed by them. T3 Code licence:

  ```text
  MIT License

  Copyright (c) 2026 T3 Tools Inc.

  Permission is hereby granted, free of charge, to any person obtaining a copy
  of this software and associated documentation files (the "Software"), to deal
  in the Software without restriction, including without limitation the rights
  to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
  copies of the Software, and to permit persons to whom the Software is
  furnished to do so, subject to the following conditions:

  The above copyright notice and this permission notice shall be included in all
  copies or substantial portions of the Software.

  THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
  IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
  FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
  AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
  LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
  OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
  SOFTWARE.
  ```

- **Segoe UI** (including Segoe UI Variable), **Segoe Fluent Icons** and **Segoe MDL2 Assets** are
  Windows system fonts. Glaze uses the copies installed with Windows and does not redistribute them.
- The bar and tray glyphs in `crates/bars/assets/icons` and the Glaze logo in `assets/logo` are
  original Glaze artwork.

## Wallpapers

[themes/CREDITS.md](themes/CREDITS.md) records the author, licence, source and changes for every
bundled file, and [themes/catalog.json](themes/catalog.json) holds the same data in machine-readable
form. Studio reads it to show each wallpaper's author, licence and source, in the wallpaper's
details and on its **About** page. Upstream licence texts are in [themes/licenses/](themes/licenses/).
Keep all three with any copy of the themes.

| Licence | Themes |
|---|---|
| CC BY 4.0 | charge-city, cozy-fireplace, spring-forest (Blender Foundation); milky-way (ESO/C. Malin) |
| CC BY-SA 4.0 | KDE Plasma wallpapers: waterfall-dusk, waterfall-day, coast-night, nexus, nuvole-night, lantern-rain, paper-pines, paper-pines-dusk (Krystian Zajdel); high-peak-snow, high-peak-night (Andy Betts; Studio's welcome screen shows the second, scaled to 2560×1440); violet-fans (Lucas Andrade); honeywave (Ken Vermette); flow-night (Sandra Smukaste); scarlet-tree-day, scarlet-tree-night (axo1otl); tide-line (Nikita Babin); first-ice (Santiago Cézar); low-poly-lake (Alesya Khoteeva). Pop!_OS wallpapers: ice-cave, desert-outpost, jungle-outpost (Nick Nazzaro for System76) |
| CC BY-SA 3.0 | GNOME backgrounds: pearl-petals, dark-ridges, light-ridges, ember-stripes, pixel-fire, neon-edges, golden-fold (Jakub Steiner) |
| CC0 1.0 | great-wave (Katsushika Hokusai; The Metropolitan Museum of Art, Open Access) |
| MIT | fluids (Pavel Dobryakov); star-nest (Pablo Román Andrioli); vanta-waves (Teng Bao, three.js authors) |
| Apache 2.0 | mesh-gradient, mesh-beach, god-rays, warp, neuro-noise (Paper, [Paper Shaders](https://shaders.paper.design), with its NOTICE in [themes/licenses/](themes/licenses/paper-shaders-Apache-2.0.txt)) |
| **CC BY-NC-SA 3.0** | rain-city, rain-city-amber, rain-city-midnight (Dani John; Martijn Steinrucken); seascape, seascape-midnight (Alexander Alekseev); snow-city, snow-forest, snowfall (Andrew Baldwin; Dani John) |

The rain and snow themes use separately credited backgrounds: a Hong Kong photograph by David Iliff
(CC BY 3.0) and a frame from Blender's *Spring* (CC BY 4.0).

**Non-commercial.** The eight CC BY-NC-SA themes may be shared freely, with credit and under the
same licence, but not sold or included in a commercial distribution. Their names say
"non-commercial", and their catalog entries have `noncommercial: true`.

The hidden examples in `themes/examples/` use NASA media (not copyrighted in the US; no NASA
endorsement implied), Khronos glTF sample models (Fox: model CC0 1.0, rig and animation CC BY 4.0;
SimpleSkin: CC0 1.0, with credits in each folder's `UPSTREAM.md`), and original Glaze content.

## Color palettes

Studio's ready-made themes use colors these projects publish. No code or artwork of theirs is
included, and none of them endorses Glaze.

| Palette | Project | Licence |
|---|---|---|
| Catppuccin (Latte, Macchiato, Mocha) | [catppuccin/catppuccin](https://github.com/catppuccin/catppuccin), © 2021-present Catppuccin Org | MIT |
| Dracula | [dracula/dracula-theme](https://github.com/dracula/dracula-theme), © Dracula Theme | MIT |
| Everforest | [sainnhe/everforest](https://github.com/sainnhe/everforest), © sainnhe | MIT |
| Flexoki | [Flexoki](https://stephango.com/flexoki) by Steph Ango | MIT |
| GitHub Light | [Primer](https://primer.style), GitHub | see the project |
| Gruvbox | [morhetz/gruvbox](https://github.com/morhetz/gruvbox) | MIT/X11 |
| Kanagawa (Wave, Dragon, Lotus) | [rebelot/kanagawa.nvim](https://github.com/rebelot/kanagawa.nvim) | MIT |
| Nord | [Nord](https://www.nordtheme.com), © 2016-present Sven Greb | MIT |
| One Dark | [atom/atom](https://github.com/atom/atom), © 2016 GitHub Inc. | MIT |
| Oxocarbon | [nyoom-engineering/oxocarbon.nvim](https://github.com/nyoom-engineering/oxocarbon.nvim) | MIT |
| Rosé Pine (main, Moon, Dawn) | [rose-pine](https://github.com/rose-pine) | MIT |
| Solarized | [Solarized](https://ethanschoonover.com/solarized/) by Ethan Schoonover | MIT |
| Tokyo Night (Night, Storm) | [folke/tokyonight.nvim](https://github.com/folke/tokyonight.nvim) | Apache-2.0 |

## Effects

The shaders in `effects/` are original Glaze work, except **`rain`**. Its drop field and refraction
are adapted from "Heartfelt" by Martijn Steinrucken (BigWings), CC BY-NC-SA 3.0, so the rain effect is
non-commercial too. Each effect's preview image is a crop of a photo credited in its `CREDITS.txt`
(David Iliff, CC BY 3.0; Blender Foundation's *Spring*, CC BY 4.0; NASA).

## Plugins and online services

The bundled plugins (Discord, Docker, Grok, OBS, T3 Code, Tailscale, Weather, RSS) are Glaze code;
their Rust dependencies are in the crates file. Discord, Docker, OBS, Tailscale, Grok and T3 Code are
names and trademarks of their owners. Glaze is not affiliated with or endorsed by them.

- **Weather data** comes from [Open-Meteo.com](https://open-meteo.com), which publishes it under
  CC BY 4.0. Place search uses the Open-Meteo geocoding API.
- **Crypto prices** come from the [CoinGecko](https://www.coingecko.com) API.
- **Exchange rates** in the launcher come from the [Exchange Rate API](https://www.exchangerate-api.com),
  which asks for that credit; the answer shows it.

## Emoji names

The launcher's list of emoji, their names and search words is made from Unicode's `emoji-test.txt`
15.1 and the English annotations of CLDR 46.

```text
UNICODE LICENSE V3

COPYRIGHT AND PERMISSION NOTICE

Copyright © 2004-2024 Unicode, Inc.

NOTICE TO USER: Carefully read the following legal agreement. BY
DOWNLOADING, INSTALLING, COPYING OR OTHERWISE USING DATA FILES, AND/OR
SOFTWARE, YOU UNEQUIVOCALLY ACCEPT, AND AGREE TO BE BOUND BY, ALL OF THE
TERMS AND CONDITIONS OF THIS AGREEMENT. IF YOU DO NOT AGREE, DO NOT
DOWNLOAD, INSTALL, COPY, DISTRIBUTE OR USE THE DATA FILES OR SOFTWARE.

Permission is hereby granted, free of charge, to any person obtaining a
copy of data files and any associated documentation (the "Data Files") or
software and any associated documentation (the "Software") to deal in the
Data Files or Software without restriction, including without limitation
the rights to use, copy, modify, merge, publish, distribute, and/or sell
copies of the Data Files or Software, and to permit persons to whom the
Data Files or Software are furnished to do so, provided that either (a)
this copyright and permission notice appear with all copies of the Data
Files or Software, or (b) this copyright and permission notice appear in
associated Documentation.

THE DATA FILES AND SOFTWARE ARE PROVIDED "AS IS", WITHOUT WARRANTY OF ANY
KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT OF
THIRD PARTY RIGHTS.

IN NO EVENT SHALL THE COPYRIGHT HOLDER OR HOLDERS INCLUDED IN THIS NOTICE
BE LIABLE FOR ANY CLAIM, OR ANY SPECIAL INDIRECT OR CONSEQUENTIAL DAMAGES,
OR ANY DAMAGES WHATSOEVER RESULTING FROM LOSS OF USE, DATA OR PROFITS,
WHETHER IN AN ACTION OF CONTRACT, NEGLIGENCE OR OTHER TORTIOUS ACTION,
ARISING OUT OF OR IN CONNECTION WITH THE USE OR PERFORMANCE OF THE DATA
FILES OR SOFTWARE.

Except as contained in this notice, the name of a copyright holder shall
not be used in advertising or otherwise to promote the sale, use or other
dealings in these Data Files or Software without prior written
authorization of the copyright holder.

SPDX-License-Identifier: Unicode-3.0
```

## Programs whose windows need care

`crates/shell/src/tiling/applications.txt` is adapted from the list in
[komorebi-application-specific-configuration](https://github.com/LGUG2Z/komorebi-application-specific-configuration),
Copyright (c) 2024 Jade Iqbal, MIT ([licence](crates/shell/src/tiling/applications.LICENSE)). Nothing else of
komorebi is in Glaze.

## Tidying what is dictated

`crates/wording/src/cleaner` is after Hex's `src/dictation/cleanup`
([anomalyco/hex](https://github.com/anomalyco/hex) at bac78fb1), Copyright (c) 2026 Christopher Langton,
MIT ([licence](crates/wording/src/cleaner/LICENSE)): reading the model's answers and the rules for what
may be left out, numbers, addresses, code and times. Running the model, Arabic, lists, line breaks and
spellings are Glaze's own.

## Speech files, downloaded by the person

Not part of Glaze's packages. Dictation gets them from where their makers publish them, once somebody
presses Download, each in a fixed version (`crates/capture/src/speech.rs`):

- [transcribe.cpp](https://github.com/handy-computer/transcribe.cpp) 0.6.0 with
  [ggml](https://github.com/ggml-org/ggml), both MIT. Their licence texts are kept beside them.
- [Cohere Transcribe 2.0](https://huggingface.co/CohereLabs) and its nano size, © Cohere, Apache-2.0,
  as converted by [handy-computer](https://huggingface.co/handy-computer).
- [Whisper small](https://huggingface.co/openai/whisper-small), © OpenAI, Apache-2.0, converted by the same.
- [Silero VAD](https://github.com/snakers4/silero-vad) 6.2, © Silero Team, MIT, converted by the same.
- [Hex's](https://github.com/anomalyco/hex) cleanup tagger 3, Apache-2.0, unmodified, made from
  [Ettin](https://huggingface.co/jhu-clsp/ettin-encoder-32m), © Johns Hopkins University, MIT.
- Microsoft's Visual C++ runtime, unmodified, from the package
  [msvc-runtime](https://pypi.org/project/msvc-runtime/), under the terms below.

## Reading files, downloaded when words in a picture are first wanted

Not part of Glaze's packages either (`crates/reading/src/files.rs`): the line finder and the readers of
[PP-OCRv6 and PP-OCRv5](https://github.com/PaddlePaddle/PaddleOCR), © PaddlePaddle Authors, Apache-2.0,
unmodified, as [PaddlePaddle](https://huggingface.co/PaddlePaddle) publishes them.

## Microsoft Visual C++ runtime

Release packages may include Microsoft Visual C++ runtime DLLs (`vcruntime140.dll`,
`vcruntime140_1.dll`, `msvcp140*.dll` and others from `Microsoft.VC145.CRT`) next to the programs
and the native plugin commands. They are © Microsoft Corporation and are not covered by any licence
Glaze grants. They are redistributed unmodified, under the Distributable Code terms of the Microsoft
Visual Studio 2026 licence, as listed in Microsoft's
[Visual Studio redistribution list](https://learn.microsoft.com/visualstudio/releases/2026/redistribution).

## Other runtime components

These parts of Windows are used where they are installed and are not redistributed:

- the Microsoft Edge **WebView2 Runtime**, for `web` wallpapers;
- **Direct2D**, **DirectWrite**, **Direct3D 12**, **Media Foundation** and **WIC**.
