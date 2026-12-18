#!/bin/sh
# Builds llama.cpp for the llama worker, from the source pinned in
# reference/sources.json (fetch it with `uv run scripts/fetch_sources.py`).
#
# The upstream way: llama.cpp's own CMake build with the settings its
# build-xcframework.sh uses for macOS, here for arm64 only, as static
# libraries with Metal and the Metal shaders built in. Use --server SRC BUILD
# for GPUI's separate, self-contained loopback server on the current host.
# For the worker, common/ is built (for common/chat), mtmd has video/ffmpeg
# disabled (for local VLM vision projectors such as Inkling 2 Mini's mmproj),
# and there is no BLAS. llama.cpp's server, tools, examples, HTTPS and
# subprocess code and the llguidance grammar library are not built; its own
# grammar sampler, part of libllama, is. The libraries are joined into one
# archive, .llama/lib/libllamacpp.a, which leaves out common's HTTP client
# library (cpp-httplib) so the worker cannot link any of it. Two build jobs at
# low priority. GPUI builds can also use system CMake when uv is unavailable.
set -eu
if [ "${1:-}" = --server ]; then
	server=ON
	arch=$(uname -m)
	src=$2
	build=$3
else
	cd "$(dirname "$0")"
	server=OFF
	arch=arm64
	src=../reference/src/llama.cpp
	build=.llama/build
fi
cmake="uv tool run --from cmake==4.5.1 cmake"
if [ "$server" = ON ] && ! command -v uv >/dev/null; then cmake=cmake; fi
nice -n 10 $cmake -S "$src" -B "$build" \
	-DCMAKE_BUILD_TYPE=Release \
	-DCMAKE_OSX_ARCHITECTURES="$arch" \
	-DCMAKE_OSX_DEPLOYMENT_TARGET=15.0 \
	-DBUILD_SHARED_LIBS=OFF \
	-DLLAMA_BUILD_COMMON=ON \
	-DLLAMA_BUILD_APP=OFF \
	-DLLAMA_BUILD_EXAMPLES=OFF \
	-DLLAMA_BUILD_TOOLS="$server" \
	-DLLAMA_BUILD_TESTS=OFF \
	-DLLAMA_BUILD_SERVER="$server" \
	-DLLAMA_BUILD_UI=OFF \
	-DLLAMA_USE_PREBUILT_UI=OFF \
	-DLLAMA_BUILD_MTMD=ON \
	-DMTMD_VIDEO=OFF \
	-DLLAMA_OPENSSL=OFF \
	-DLLAMA_SUBPROCESS=OFF \
	-DLLAMA_LLGUIDANCE=OFF \
	-DGGML_METAL=ON \
	-DGGML_METAL_EMBED_LIBRARY=ON \
	-DGGML_BLAS="$server" \
	-DGGML_OPENMP=OFF \
	-DGGML_NATIVE=OFF
if [ "$server" = ON ]; then
	nice -n 10 $cmake --build "$build" --config Release --target llama-server -j 2
	exit 0
fi
nice -n 10 $cmake --build .llama/build --config Release --target llama-common mtmd -j 2
mkdir -p .llama/lib
libtool -static -no_warning_for_no_symbols -o .llama/lib/libllamacpp.a \
	.llama/build/common/libllama-common.a \
	.llama/build/common/libllama-common-base.a \
	.llama/build/tools/mtmd/libmtmd.a \
	.llama/build/vendor/hash/libvendor-hash.a \
	.llama/build/vendor/wuffs/libvendor-wuffs.a \
	.llama/build/src/libllama.a \
	.llama/build/ggml/src/libggml.a \
	.llama/build/ggml/src/libggml-base.a \
	.llama/build/ggml/src/libggml-cpu.a \
	.llama/build/ggml/src/ggml-metal/libggml-metal.a
echo "$(pwd)/.llama/lib/libllamacpp.a"
