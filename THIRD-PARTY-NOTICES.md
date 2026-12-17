# Third-party notices

SpaleVoice itself is under the MIT licence (see `LICENSE`). It is built on the
open-source components below, each of which stays under its own licence.

The MIT, ISC and BSD licences below require that the copyright notice and
permission notice be included with substantial portions of the software; the
Apache-2.0 ones also require a copy of the licence with a distribution.

| Component | Licence | Used for |
|---|---|---|
| [Tauri](https://github.com/tauri-apps/tauri) and its plugins (single-instance, global-shortcut) | MIT or Apache-2.0 | the application shell, windows, tray and hotkeys |
| [Microsoft Edge WebView2](https://developer.microsoft.com/microsoft-edge/webview2/) | Microsoft's own terms, installed by Windows | rendering, Web Audio capture |
| [webview2-com](https://github.com/wravery/webview2-rs) | MIT | the microphone permission handler |
| [windows-rs](https://github.com/microsoft/windows-rs) | MIT or Apache-2.0 | typing into the focused window, the clipboard, the bubble window |
| [serde](https://github.com/serde-rs/serde), [serde_json](https://github.com/serde-rs/json) | MIT or Apache-2.0 | settings and the bridge |
| [ureq](https://github.com/algesten/ureq) with [rustls](https://github.com/rustls/rustls) | MIT or Apache-2.0 (rustls also ISC) | transcription requests and model downloads |
| [sha2](https://github.com/RustCrypto/hashes), [base64](https://github.com/marshallpierce/rust-base64), [getrandom](https://github.com/rust-random/getrandom), [unicode-normalization](https://github.com/unicode-rs/unicode-normalization) | MIT or Apache-2.0 | checks, encoding, random ids, text |
| [tauri-winrt-notification](https://github.com/tauri-apps/winrt-notification) | MIT or Apache-2.0 | the "dictation is ready" notification |
| [React](https://github.com/facebook/react) + React DOM | MIT | every window's interface |
| [lucide-react](https://github.com/lucide-icons/lucide) | ISC | icons |
| [Freefall](https://github.com/walidboulanouar/freefall) | MIT, © 2026 Freefall contributors | the look of AI control's pill (measures, colours and springs of its Mac app), and the program AI control runs on, as [Freefall for Windows](https://github.com/spixyy7/freefall-windows), in the folder `freefall` |
| [Python](https://www.python.org) 3.13, embeddable package | PSF-2.0; licence in `freefall/brain/python/LICENSE.txt` | runs Freefall |
| the Python packages Freefall needs (listed below) | see below; each one's licence text is in its `.dist-info` folder under `freefall/brain/python/Lib/site-packages` | Freefall |
| [Silero VAD](https://github.com/snakers4/silero-vad) 6.3, the 16 kHz model | MIT, © 2020-present Silero Team | the voice detector of dictation: its weights, in `src/renderer/engine/silero-vad.bin` |
| [Piper](https://github.com/rhasspy/piper) voice `en_US-ljspeech` | trained on the [LJ Speech dataset](https://keithito.com/LJ-Speech-Dataset/), public domain | it spoke the one sentence in `src-tauri/assets/allow-or-decline.wav`. Neither Piper nor the voice is included |
| [UI SFX](https://github.com/romainsimon/uisfx) "minimal" and "zen" sounds | CC0 1.0 (public domain) | the Minimal and Zen cue sounds, in `src/renderer/public/sounds` |
| [Vite](https://github.com/vitejs/vite) | MIT | building the interface (build-time only) |
| [TypeScript](https://github.com/microsoft/TypeScript) | Apache-2.0 | build-time only |

Typefaces are the operating system's own (`system-ui`, Segoe UI, and the
platform monospace). No font files are bundled or redistributed.

Transcription is performed by whichever third-party service the user selects and
supplies a key for — OpenAI or ElevenLabs — or by a server the user runs and
enters the address of. Those services are used under the user's own account and
their own terms; they are not redistributed with, or part of, this software.

### The Python packages in the folder `freefall`

They come with Freefall, unmodified except that parts it never uses are left
out. The licence text of each is in its `.dist-info` folder.

| Licence | Packages |
|---|---|
| MIT | annotated-types, anyio, attrs, h11, httpx-sse, jsonschema, jsonschema-specifications, mcp, mss, pydantic, pydantic-core, pydantic-settings, PyJWT, referencing, rpds-py, typing-inspection |
| BSD-3-Clause | click, httpcore, httpx, idna, pycparser, python-dotenv, sse-starlette, starlette, uvicorn, websockets |
| Apache-2.0 | msgpack, python-multipart, python-socks |
| Apache-2.0 or BSD-3-Clause | cryptography (with OpenSSL, Apache-2.0) |
| MIT-0 | cffi |
| MIT-CMU | Pillow |
| MPL-2.0 | [certifi](https://github.com/certifi/python-certifi), source at that address |
| PSF-2.0 | typing_extensions, pywin32 |

### Local models, downloaded on request

None of these is in the installer. Each is fetched from its own publisher only
when the user asks for it under Settings → On this computer, and is used
unmodified.

| Component | Licence | Source |
|---|---|---|
| [whisper.cpp](https://github.com/ggml-org/whisper.cpp) and its Whisper conversions | MIT | the engine and the general Whisper models |
| [Silero VAD](https://github.com/snakers4/silero-vad) (whisper.cpp conversion) | MIT | the voice detector whisper.cpp runs before a model |
| Serbian Whisper fine-tunes by [Sagicc](https://huggingface.co/Sagicc/Whisper.cpp) | MIT (base model: OpenAI Whisper, MIT) | Whisper Small · Serbian, Whisper Large v3 · Serbian |
| [sherpa-onnx](https://github.com/k2-fsa/sherpa-onnx) with ONNX Runtime | Apache-2.0 / MIT | the engine for Parakeet and Cohere Transcribe |
| [NVIDIA Parakeet TDT 0.6B v2](https://huggingface.co/nvidia/parakeet-tdt-0.6b-v2), sherpa-onnx int8 export | CC-BY-4.0 | Parakeet v2 · English. © NVIDIA Corporation; licensed under CC BY 4.0 (<https://creativecommons.org/licenses/by/4.0/>); quantised to int8 by k2-fsa |
| [Cohere Transcribe](https://huggingface.co/CohereLabs/cohere-transcribe-03-2026), sherpa-onnx int8 export | Apache-2.0 | Cohere Transcribe · English |

## Licence texts

### MIT

```
Permission is hereby granted, free of charge, to any person obtaining a copy of
this software and associated documentation files (the "Software"), to deal in
the Software without restriction, including without limitation the rights to
use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of
the Software, and to permit persons to whom the Software is furnished to do so,
subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS
FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR
COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER
IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN
CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
```

### ISC

```
Permission to use, copy, modify, and/or distribute this software for any purpose
with or without fee is hereby granted, provided that the above copyright notice
and this permission notice appear in all copies.

THE SOFTWARE IS PROVIDED "AS IS" AND THE AUTHOR DISCLAIMS ALL WARRANTIES WITH
REGARD TO THIS SOFTWARE INCLUDING ALL IMPLIED WARRANTIES OF MERCHANTABILITY AND
FITNESS. IN NO EVENT SHALL THE AUTHOR BE LIABLE FOR ANY SPECIAL, DIRECT,
INDIRECT, OR CONSEQUENTIAL DAMAGES OR ANY DAMAGES WHATSOEVER RESULTING FROM LOSS
OF USE, DATA OR PROFITS, WHETHER IN AN ACTION OF CONTRACT, NEGLIGENCE OR OTHER
TORTIOUS ACTION, ARISING OUT OF OR IN CONNECTION WITH THE USE OR PERFORMANCE OF
THIS SOFTWARE.
```

### BSD-2-Clause

```
Redistribution and use in source and binary forms, with or without modification,
are permitted provided that the following conditions are met:

1. Redistributions of source code must retain the above copyright notice, this
   list of conditions and the following disclaimer.
2. Redistributions in binary form must reproduce the above copyright notice,
   this list of conditions and the following disclaimer in the documentation
   and/or other materials provided with the distribution.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS" AND
ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE IMPLIED
WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE FOR
ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES
HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT
LIABILITY, OR TORT ARISING IN ANY WAY OUT OF THE USE OF THIS SOFTWARE, EVEN IF
ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
```

### BSD-3-Clause (Chromium)

As BSD-2-Clause, plus: neither the name of the copyright holder nor the names of
its contributors may be used to endorse or promote products derived from this
software without specific prior written permission.

### Apache-2.0

The full text is at <https://www.apache.org/licenses/LICENSE-2.0>. In summary, it
grants use, reproduction and distribution, requires that a copy of the licence
accompany the distribution, that modified files be marked as changed, and that
any NOTICE file be preserved. TypeScript is used unmodified.
