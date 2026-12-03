# QVAC media search in Cloak Dev

On an Apple Silicon Mac, open **Library & Recipes → Media search**, choose a folder you already approved in Library, and describe a screenshot or sound. Select a result to open the original image or play the original clip.

This development pack supports local PNG files up to 16 megapixels and WAV clips up to 10 seconds, each at most 32 MiB. The worker ranks all supported files in the selected collection for each query. It has no network access. No embeddings or media copies are retained after a completed search.

## Stage the tested pack

From this directory, prepare the locked JavaScript dependencies and the two GGUF files. These commands use the network when a developer deliberately stages the pack. Cloak itself never downloads it.

```sh
deps=$(mktemp -d -t cloak-media-deps)
cp package.json package-lock.json "$deps/"
(cd "$deps" && npm ci --ignore-scripts --no-audit --no-fund)
weights=$(mktemp -d -t cloak-media-weights)
revision=6ea3e3a309d12a4779cfda98b8c19800d2d5da71
for name in embeddinggemma-2-Q8_0.gguf mmproj-embeddinggemma-2-Q8_0.gguf
do
    curl -fLsS --retry 2 "https://huggingface.co/ggml-org/embeddinggemma-2-GGUF/resolve/$revision/$name" -o "$weights/$name"
done
node stage.mjs "$deps" "$weights"
```

You can substitute directories containing the previously fetched, locked packages and weights in the last command. Staging verifies a SHA-256 manifest covering the worker, both weights, the runtime, the addon, and the included dependencies before moving the pack into the development app’s support directory. The host verifies it before every search. To inspect a second build, pass a new destination directory as the third argument.

The tested versions are Bare 1.39.0 and `@qvac/embed-llamacpp` 0.59.1. [Native addon](https://www.npmjs.com/package/@qvac/embed-llamacpp/v/0.59.1) · [Pinned model files](https://huggingface.co/ggml-org/embeddinggemma-2-GGUF/tree/6ea3e3a309d12a4779cfda98b8c19800d2d5da71)

## Stage the Windows development pack

Use the same two pinned GGUF files. In a fresh npm project containing this directory’s `package.json` and `package-lock.json`, run `npm ci --os=win32 --cpu=x64 --ignore-scripts --no-audit --no-fund`. Run the following command from this directory with the prepared project, weights, and an unused output folder.

```sh
node stage-windows.mjs "<prepared npm project>" "<GGUF folder>" "<new Windows pack directory>"
```

In Cloak on Windows, open **Voice & media → Media Search → Choose offline media pack** and select the resulting directory. Cloak verifies its contents and imports a second copy under the current user’s app-data folder. Open **Library → Add folder** to approve a collection. Return to Media Search, choose the collection and enter a description. Select a result to see the original screenshot or hear the recording.

The x64 Windows CPU worker runs in an AppContainer with zero network capabilities. Cloak grants the container read and execute access to the imported pack and read/write access to a temporary directory containing only the query and numbered input files. Windows PNG and PCM WAV limits match the Mac development pack.


The Windows pin covers 280 files. The full file-by-file SHA-256 manifest is `pack-windows.files.sha256`; its canonical LF digest is `pack-windows.sha256`. Two independent Windows hosts (Arm running x64 tooling and native x64) produced the same published npm/model contents. The stager writes the reviewed JavaScript worker with LF endings so a Windows Git checkout produces the same pack.
