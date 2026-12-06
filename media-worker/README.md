# QVAC media search in Cloak Dev

On an Apple Silicon Mac, open **Local AI & Data → Media search**, choose a folder you already approved in Library, and describe a screenshot or sound. Select a result to open the original image or play the original clip.

This development pack supports local PNG files up to 16 megapixels and WAV clips up to 10 seconds, each at most 32 MiB. The worker ranks supported files without network access. While Media search stays open, Cloak keeps up to 1,024 embeddings from the previous search in memory. It checks each file’s contents again and reuses the embedding when the contents match. Leaving Media search or changing the collection, project or privacy mode clears the index.

## Stage the tested pack

From this directory, prepare the locked JavaScript dependencies and the two GGUF files. These commands use the network when a developer deliberately stages the pack. Cloak itself never downloads it.

```sh
deps=$(mktemp -d -t cloak-media-deps)
cp package.json package-lock.json "$deps/"
npm ci --prefix "$deps" --no-audit --no-fund
weights=$(mktemp -d -t cloak-media-weights)
revision=6ea3e3a309d12a4779cfda98b8c19800d2d5da71
for name in embeddinggemma-2-Q8_0.gguf mmproj-embeddinggemma-2-Q8_0.gguf
do
    curl -fLsS --retry 2 "https://huggingface.co/ggml-org/embeddinggemma-2-GGUF/resolve/$revision/$name" -o "$weights/$name"
done
node stage.mjs "$deps" "$weights"
```

You can substitute directories containing the previously fetched, locked packages and weights in the last command. If the Mac v1 pack is already staged, pass that folder as both input directories to build v2 with the same verified weights. Staging verifies a SHA-256 manifest covering the worker, both weights, the runtime, the addon, and the included dependencies before moving the pack into the development app’s support directory. The host verifies it before every search. To inspect a second build, pass a new destination directory as the third argument.

The tested versions are Bare 1.39.0 and `@qvac/embed-llamacpp` 0.59.1. [Native addon](https://www.npmjs.com/package/@qvac/embed-llamacpp/v/0.59.1) · [Pinned model files](https://huggingface.co/ggml-org/embeddinggemma-2-GGUF/tree/6ea3e3a309d12a4779cfda98b8c19800d2d5da71)
