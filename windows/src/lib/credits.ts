// Written by scripts/windows_credits.py from the lock files, Cargo's registry,
// windows/node_modules and the model catalog. Run it again instead of editing.

export interface CreditEntry {
  name: string;
  /** A version, or a model's Hugging Face repository. */
  version: string;
  /** `null` when the part's licence was not on the machine that wrote this file. */
  licence: string | null;
}

export const PROGRAMS: CreditEntry[] = [
  {
    "name": "llama.cpp",
    "version": "b12858",
    "licence": "MIT"
  },
  {
    "name": "Tor",
    "version": "0.4.9.16",
    "licence": "BSD-3-Clause"
  },
  {
    "name": "libevent",
    "version": "with Tor 0.4.9.16",
    "licence": "BSD-3-Clause"
  },
  {
    "name": "Firecrawl Local",
    "version": "0.1.1",
    "licence": "AGPL-3.0"
  },
  {
    "name": "Browser Use",
    "version": "1.0.9",
    "licence": "MIT"
  }
];

export const MODELS: CreditEntry[] = [
  {
    "name": "Inkling 2 Mini (Compact + Vision · Ora 2.6bpw)",
    "version": "oracomputing/Inkling-2-Mini-Ora-GGUF",
    "licence": "Apache-2.0"
  },
  {
    "name": "Inkling 2 Mini (Ultra-Compact + Vision · Ora 2.4bpw)",
    "version": "oracomputing/Inkling-2-Mini-Ora-GGUF",
    "licence": "Apache-2.0"
  },
  {
    "name": "SmolLM2 360M Instruct",
    "version": "HuggingFaceTB/SmolLM2-360M-Instruct-GGUF",
    "licence": "Apache-2.0"
  },
  {
    "name": "Qwen3 4B",
    "version": "Qwen/Qwen3-4B-GGUF",
    "licence": "Apache-2.0"
  },
  {
    "name": "Qwen 3.5 4B (Fast + Vision)",
    "version": "mlx-community/Qwen3.5-4B-MLX-4bit",
    "licence": "Apache-2.0"
  },
  {
    "name": "Qwen 3.8 27B (Coding + Vision)",
    "version": "lmstudio-community/Qwen3.8-27B-MLX-4bit",
    "licence": "Apache-2.0"
  },
  {
    "name": "Inkling 2 Mini Cyber (Security + Vision · IQ4_NL)",
    "version": "sergiogmn/Inkling-2-Mini-Cyber-GGUF",
    "licence": "Apache-2.0"
  },
  {
    "name": "Inkling 2 Mini Cyber (36 GB+ · Q6_K)",
    "version": "sergiogmn/Inkling-2-Mini-Cyber-GGUF",
    "licence": "Apache-2.0"
  }
];

export const NPM: CreditEntry[] = [
  {
    "name": "@tauri-apps/api",
    "version": "2.11.1",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "@tauri-apps/plugin-dialog",
    "version": "2.7.3",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "@tauri-apps/plugin-updater",
    "version": "2.12.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "@ungap/structured-clone",
    "version": "1.4.0",
    "licence": "ISC"
  },
  {
    "name": "bail",
    "version": "2.0.2",
    "licence": "MIT"
  },
  {
    "name": "ccount",
    "version": "2.0.1",
    "licence": "MIT"
  },
  {
    "name": "character-entities",
    "version": "2.0.2",
    "licence": "MIT"
  },
  {
    "name": "character-entities-html4",
    "version": "2.1.0",
    "licence": "MIT"
  },
  {
    "name": "character-entities-legacy",
    "version": "3.0.0",
    "licence": "MIT"
  },
  {
    "name": "character-reference-invalid",
    "version": "2.0.1",
    "licence": "MIT"
  },
  {
    "name": "comma-separated-tokens",
    "version": "2.0.3",
    "licence": "MIT"
  },
  {
    "name": "commander",
    "version": "8.3.0",
    "licence": "MIT"
  },
  {
    "name": "debug",
    "version": "4.4.3",
    "licence": "MIT"
  },
  {
    "name": "decode-named-character-reference",
    "version": "1.3.0",
    "licence": "MIT"
  },
  {
    "name": "dequal",
    "version": "2.0.3",
    "licence": "MIT"
  },
  {
    "name": "devlop",
    "version": "1.1.0",
    "licence": "MIT"
  },
  {
    "name": "entities",
    "version": "9.0.0",
    "licence": "BSD-2-Clause"
  },
  {
    "name": "escape-string-regexp",
    "version": "5.0.0",
    "licence": "MIT"
  },
  {
    "name": "estree-util-is-identifier-name",
    "version": "3.0.0",
    "licence": "MIT"
  },
  {
    "name": "extend",
    "version": "3.0.2",
    "licence": "MIT"
  },
  {
    "name": "hast-util-from-dom",
    "version": "5.0.1",
    "licence": "ISC"
  },
  {
    "name": "hast-util-from-html",
    "version": "2.1.0",
    "licence": "MIT"
  },
  {
    "name": "hast-util-from-html-isomorphic",
    "version": "2.0.0",
    "licence": "MIT"
  },
  {
    "name": "hast-util-from-parse5",
    "version": "8.0.4",
    "licence": "MIT"
  },
  {
    "name": "hast-util-parse-selector",
    "version": "4.0.0",
    "licence": "MIT"
  },
  {
    "name": "hast-util-to-jsx-runtime",
    "version": "2.3.7",
    "licence": "MIT"
  },
  {
    "name": "hast-util-to-text",
    "version": "4.0.5",
    "licence": "MIT"
  },
  {
    "name": "hast-util-whitespace",
    "version": "3.0.0",
    "licence": "MIT"
  },
  {
    "name": "hastscript",
    "version": "9.0.3",
    "licence": "MIT"
  },
  {
    "name": "html-url-attributes",
    "version": "3.0.1",
    "licence": "MIT"
  },
  {
    "name": "inline-style-parser",
    "version": "0.2.9",
    "licence": "MIT"
  },
  {
    "name": "is-alphabetical",
    "version": "2.0.1",
    "licence": "MIT"
  },
  {
    "name": "is-alphanumerical",
    "version": "2.0.1",
    "licence": "MIT"
  },
  {
    "name": "is-decimal",
    "version": "2.0.1",
    "licence": "MIT"
  },
  {
    "name": "is-hexadecimal",
    "version": "2.0.1",
    "licence": "MIT"
  },
  {
    "name": "is-plain-obj",
    "version": "4.1.0",
    "licence": "MIT"
  },
  {
    "name": "katex",
    "version": "0.16.47",
    "licence": "MIT"
  },
  {
    "name": "longest-streak",
    "version": "3.1.0",
    "licence": "MIT"
  },
  {
    "name": "lucide-react",
    "version": "0.511.0",
    "licence": "ISC"
  },
  {
    "name": "markdown-table",
    "version": "3.1.0",
    "licence": "MIT"
  },
  {
    "name": "mdast-util-find-and-replace",
    "version": "3.0.5",
    "licence": "MIT"
  },
  {
    "name": "mdast-util-from-markdown",
    "version": "2.1.0",
    "licence": "MIT"
  },
  {
    "name": "mdast-util-gfm",
    "version": "3.1.0",
    "licence": "MIT"
  },
  {
    "name": "mdast-util-gfm-autolink-literal",
    "version": "2.1.2",
    "licence": "MIT"
  },
  {
    "name": "mdast-util-gfm-footnote",
    "version": "2.1.0",
    "licence": "MIT"
  },
  {
    "name": "mdast-util-gfm-strikethrough",
    "version": "2.0.1",
    "licence": "MIT"
  },
  {
    "name": "mdast-util-gfm-table",
    "version": "2.0.1",
    "licence": "MIT"
  },
  {
    "name": "mdast-util-gfm-task-list-item",
    "version": "2.0.1",
    "licence": "MIT"
  },
  {
    "name": "mdast-util-math",
    "version": "3.0.0",
    "licence": "MIT"
  },
  {
    "name": "mdast-util-mdx-expression",
    "version": "2.0.1",
    "licence": "MIT"
  },
  {
    "name": "mdast-util-mdx-jsx",
    "version": "3.2.2",
    "licence": "MIT"
  },
  {
    "name": "mdast-util-mdxjs-esm",
    "version": "2.0.1",
    "licence": "MIT"
  },
  {
    "name": "mdast-util-phrasing",
    "version": "4.1.0",
    "licence": "MIT"
  },
  {
    "name": "mdast-util-to-hast",
    "version": "13.2.2",
    "licence": "MIT"
  },
  {
    "name": "mdast-util-to-markdown",
    "version": "2.2.5",
    "licence": "MIT"
  },
  {
    "name": "mdast-util-to-string",
    "version": "4.0.0",
    "licence": "MIT"
  },
  {
    "name": "micromark",
    "version": "4.0.3",
    "licence": "MIT"
  },
  {
    "name": "micromark-core-commonmark",
    "version": "2.0.4",
    "licence": "MIT"
  },
  {
    "name": "micromark-extension-gfm",
    "version": "3.0.0",
    "licence": "MIT"
  },
  {
    "name": "micromark-extension-gfm-autolink-literal",
    "version": "2.1.0",
    "licence": "MIT"
  },
  {
    "name": "micromark-extension-gfm-footnote",
    "version": "2.1.0",
    "licence": "MIT"
  },
  {
    "name": "micromark-extension-gfm-strikethrough",
    "version": "2.1.0",
    "licence": "MIT"
  },
  {
    "name": "micromark-extension-gfm-table",
    "version": "2.1.2",
    "licence": "MIT"
  },
  {
    "name": "micromark-extension-gfm-tagfilter",
    "version": "2.0.0",
    "licence": "MIT"
  },
  {
    "name": "micromark-extension-gfm-task-list-item",
    "version": "2.1.0",
    "licence": "MIT"
  },
  {
    "name": "micromark-extension-math",
    "version": "3.1.0",
    "licence": "MIT"
  },
  {
    "name": "micromark-factory-destination",
    "version": "2.0.1",
    "licence": "MIT"
  },
  {
    "name": "micromark-factory-label",
    "version": "2.0.1",
    "licence": "MIT"
  },
  {
    "name": "micromark-factory-space",
    "version": "2.1.0",
    "licence": "MIT"
  },
  {
    "name": "micromark-factory-title",
    "version": "2.0.1",
    "licence": "MIT"
  },
  {
    "name": "micromark-factory-whitespace",
    "version": "2.0.1",
    "licence": "MIT"
  },
  {
    "name": "micromark-util-character",
    "version": "2.1.1",
    "licence": "MIT"
  },
  {
    "name": "micromark-util-chunked",
    "version": "2.0.1",
    "licence": "MIT"
  },
  {
    "name": "micromark-util-classify-character",
    "version": "2.0.1",
    "licence": "MIT"
  },
  {
    "name": "micromark-util-combine-extensions",
    "version": "2.0.1",
    "licence": "MIT"
  },
  {
    "name": "micromark-util-decode-numeric-character-reference",
    "version": "2.0.2",
    "licence": "MIT"
  },
  {
    "name": "micromark-util-decode-string",
    "version": "2.0.1",
    "licence": "MIT"
  },
  {
    "name": "micromark-util-edit-map",
    "version": "1.0.0",
    "licence": "MIT"
  },
  {
    "name": "micromark-util-encode",
    "version": "2.0.1",
    "licence": "MIT"
  },
  {
    "name": "micromark-util-html-tag-name",
    "version": "2.0.1",
    "licence": "MIT"
  },
  {
    "name": "micromark-util-normalize-identifier",
    "version": "2.0.1",
    "licence": "MIT"
  },
  {
    "name": "micromark-util-resolve-all",
    "version": "2.0.1",
    "licence": "MIT"
  },
  {
    "name": "micromark-util-sanitize-uri",
    "version": "2.0.1",
    "licence": "MIT"
  },
  {
    "name": "micromark-util-subtokenize",
    "version": "2.1.0",
    "licence": "MIT"
  },
  {
    "name": "micromark-util-symbol",
    "version": "2.0.1",
    "licence": "MIT"
  },
  {
    "name": "micromark-util-types",
    "version": "2.0.3",
    "licence": "MIT"
  },
  {
    "name": "ms",
    "version": "2.1.3",
    "licence": "MIT"
  },
  {
    "name": "parse-entities",
    "version": "4.0.2",
    "licence": "MIT"
  },
  {
    "name": "parse5",
    "version": "8.1.1",
    "licence": "MIT"
  },
  {
    "name": "property-information",
    "version": "7.2.0",
    "licence": "MIT"
  },
  {
    "name": "react",
    "version": "19.3.1",
    "licence": "MIT"
  },
  {
    "name": "react-dom",
    "version": "19.3.1",
    "licence": "MIT"
  },
  {
    "name": "react-markdown",
    "version": "10.1.0",
    "licence": "MIT"
  },
  {
    "name": "rehype-katex",
    "version": "7.0.1",
    "licence": "MIT"
  },
  {
    "name": "remark-gfm",
    "version": "4.0.1",
    "licence": "MIT"
  },
  {
    "name": "remark-math",
    "version": "6.0.0",
    "licence": "MIT"
  },
  {
    "name": "remark-parse",
    "version": "11.0.0",
    "licence": "MIT"
  },
  {
    "name": "remark-rehype",
    "version": "11.1.2",
    "licence": "MIT"
  },
  {
    "name": "remark-stringify",
    "version": "11.0.0",
    "licence": "MIT"
  },
  {
    "name": "scheduler",
    "version": "0.28.0",
    "licence": "MIT"
  },
  {
    "name": "space-separated-tokens",
    "version": "2.0.2",
    "licence": "MIT"
  },
  {
    "name": "stringify-entities",
    "version": "4.0.5",
    "licence": "MIT"
  },
  {
    "name": "style-to-object",
    "version": "2.0.2",
    "licence": "MIT"
  },
  {
    "name": "tailwindcss",
    "version": "4.3.5",
    "licence": "MIT"
  },
  {
    "name": "trim-lines",
    "version": "3.0.1",
    "licence": "MIT"
  },
  {
    "name": "trough",
    "version": "2.2.0",
    "licence": "MIT"
  },
  {
    "name": "unified",
    "version": "11.0.5",
    "licence": "MIT"
  },
  {
    "name": "unist-util-is",
    "version": "6.0.1",
    "licence": "MIT"
  },
  {
    "name": "unist-util-position",
    "version": "5.0.0",
    "licence": "MIT"
  },
  {
    "name": "unist-util-remove-position",
    "version": "5.0.0",
    "licence": "MIT"
  },
  {
    "name": "unist-util-stringify-position",
    "version": "4.0.0",
    "licence": "MIT"
  },
  {
    "name": "unist-util-visit",
    "version": "5.2.0",
    "licence": "MIT"
  },
  {
    "name": "unist-util-visit-parents",
    "version": "6.1.0",
    "licence": "MIT"
  },
  {
    "name": "vfile",
    "version": "6.0.3",
    "licence": "MIT"
  },
  {
    "name": "vfile-location",
    "version": "5.0.4",
    "licence": "MIT"
  },
  {
    "name": "vfile-message",
    "version": "4.0.4",
    "licence": "MIT"
  },
  {
    "name": "vite",
    "version": "6.4.6",
    "licence": "MIT"
  },
  {
    "name": "web-namespaces",
    "version": "2.0.1",
    "licence": "MIT"
  },
  {
    "name": "zwitch",
    "version": "2.0.4",
    "licence": "MIT"
  }
];

export const RUST: CreditEntry[] = [
  {
    "name": "adler2",
    "version": "2.0.1",
    "licence": "0BSD OR MIT OR Apache-2.0"
  },
  {
    "name": "aead",
    "version": "0.5.2",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "aead",
    "version": "0.6.1",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "aes",
    "version": "0.8.4",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "ahash",
    "version": "0.8.12",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "ahash",
    "version": "0.8.15",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "aho-corasick",
    "version": "1.1.5",
    "licence": "Unlicense OR MIT"
  },
  {
    "name": "alloc-no-stdlib",
    "version": "2.0.4",
    "licence": "BSD-3-Clause"
  },
  {
    "name": "alloc-stdlib",
    "version": "0.2.4",
    "licence": "BSD-3-Clause"
  },
  {
    "name": "allocator-api2",
    "version": "0.2.21",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "alloy",
    "version": "2.5.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "alloy-chains",
    "version": "0.2.39",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "alloy-consensus",
    "version": "2.5.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "alloy-consensus-any",
    "version": "2.5.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "alloy-contract",
    "version": "2.5.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "alloy-core",
    "version": "1.7.3",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "alloy-dyn-abi",
    "version": "1.7.3",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "alloy-eip2124",
    "version": "0.2.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "alloy-eip2930",
    "version": "0.2.4",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "alloy-eip7702",
    "version": "0.6.4",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "alloy-eip7928",
    "version": "0.4.13",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "alloy-eip8141",
    "version": "0.1.1",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "alloy-eips",
    "version": "2.5.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "alloy-ens",
    "version": "2.5.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "alloy-genesis",
    "version": "2.5.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "alloy-hardforks",
    "version": "0.4.11",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "alloy-json-abi",
    "version": "1.7.3",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "alloy-json-rpc",
    "version": "2.5.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "alloy-network",
    "version": "2.5.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "alloy-network-primitives",
    "version": "2.5.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "alloy-primitives",
    "version": "1.7.3",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "alloy-provider",
    "version": "2.5.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "alloy-rlp",
    "version": "0.3.17",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "alloy-rlp-derive",
    "version": "0.3.17",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "alloy-rpc-client",
    "version": "2.5.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "alloy-rpc-types",
    "version": "2.5.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "alloy-rpc-types-any",
    "version": "2.5.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "alloy-rpc-types-eth",
    "version": "2.5.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "alloy-serde",
    "version": "2.5.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "alloy-signer",
    "version": "2.5.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "alloy-signer-local",
    "version": "2.5.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "alloy-sol-macro",
    "version": "1.7.3",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "alloy-sol-macro-expander",
    "version": "1.7.3",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "alloy-sol-macro-input",
    "version": "1.7.3",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "alloy-sol-type-parser",
    "version": "1.7.3",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "alloy-sol-types",
    "version": "1.7.3",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "alloy-transport",
    "version": "2.5.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "alloy-transport-http",
    "version": "2.5.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "alloy-trie",
    "version": "0.9.9",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "alloy-tx-macros",
    "version": "2.5.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "ambient-authority",
    "version": "0.0.2",
    "licence": "Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT"
  },
  {
    "name": "anyhow",
    "version": "1.0.104",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "anyhow",
    "version": "1.0.105",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "arbitrary",
    "version": "1.5.0",
    "licence": null
  },
  {
    "name": "arboard",
    "version": "3.7.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "ark-bls12-381",
    "version": "0.6.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "ark-bn254",
    "version": "0.6.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "ark-ec",
    "version": "0.6.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "ark-ff",
    "version": "0.3.0",
    "licence": "MIT/Apache-2.0"
  },
  {
    "name": "ark-ff",
    "version": "0.4.2",
    "licence": "MIT/Apache-2.0"
  },
  {
    "name": "ark-ff",
    "version": "0.5.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "ark-ff",
    "version": "0.6.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "ark-ff-asm",
    "version": "0.3.0",
    "licence": "MIT/Apache-2.0"
  },
  {
    "name": "ark-ff-asm",
    "version": "0.4.2",
    "licence": "MIT/Apache-2.0"
  },
  {
    "name": "ark-ff-asm",
    "version": "0.5.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "ark-ff-asm",
    "version": "0.6.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "ark-ff-macros",
    "version": "0.3.0",
    "licence": "MIT/Apache-2.0"
  },
  {
    "name": "ark-ff-macros",
    "version": "0.4.2",
    "licence": "MIT/Apache-2.0"
  },
  {
    "name": "ark-ff-macros",
    "version": "0.5.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "ark-ff-macros",
    "version": "0.6.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "ark-poly",
    "version": "0.6.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "ark-serialize",
    "version": "0.3.0",
    "licence": "MIT/Apache-2.0"
  },
  {
    "name": "ark-serialize",
    "version": "0.4.2",
    "licence": "MIT/Apache-2.0"
  },
  {
    "name": "ark-serialize",
    "version": "0.5.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "ark-serialize",
    "version": "0.6.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "ark-serialize-derive",
    "version": "0.6.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "ark-std",
    "version": "0.3.0",
    "licence": "MIT/Apache-2.0"
  },
  {
    "name": "ark-std",
    "version": "0.4.0",
    "licence": "MIT/Apache-2.0"
  },
  {
    "name": "ark-std",
    "version": "0.5.0",
    "licence": "MIT/Apache-2.0"
  },
  {
    "name": "ark-std",
    "version": "0.6.0",
    "licence": "MIT/Apache-2.0"
  },
  {
    "name": "arrayref",
    "version": "0.3.9",
    "licence": "BSD-2-Clause"
  },
  {
    "name": "arrayvec",
    "version": "0.7.8",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "asn1_der",
    "version": "0.7.7",
    "licence": "BSD-2-Clause OR MIT"
  },
  {
    "name": "async-stream",
    "version": "0.3.6",
    "licence": "MIT"
  },
  {
    "name": "async-stream-impl",
    "version": "0.3.6",
    "licence": "MIT"
  },
  {
    "name": "async-trait",
    "version": "0.1.92",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "atomic-waker",
    "version": "1.1.2",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "aurora-engine-modexp",
    "version": "1.3.0",
    "licence": "CC0-1.0"
  },
  {
    "name": "auto_impl",
    "version": "1.4.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "aws-lc-rs",
    "version": "1.19.0",
    "licence": "ISC AND (Apache-2.0 OR ISC)"
  },
  {
    "name": "aws-lc-sys",
    "version": "0.47.0",
    "licence": "ISC AND (Apache-2.0 OR ISC) AND Apache-2.0 AND MIT AND BSD-3-Clause AND (Apache-2.0 OR ISC OR MIT) AND (Apache-2.0 OR ISC OR MIT-0)"
  },
  {
    "name": "axum",
    "version": "0.8.9",
    "licence": "MIT"
  },
  {
    "name": "axum-core",
    "version": "0.5.6",
    "licence": "MIT"
  },
  {
    "name": "base16ct",
    "version": "0.2.0",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "base16ct",
    "version": "1.0.0",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "base64",
    "version": "0.13.1",
    "licence": "MIT/Apache-2.0"
  },
  {
    "name": "base64",
    "version": "0.22.1",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "base64",
    "version": "0.23.1",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "base64ct",
    "version": "1.8.3",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "bit-set",
    "version": "0.8.0",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "bit-vec",
    "version": "0.8.0",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "bitcoin-consensus-encoding",
    "version": "1.3.0",
    "licence": "CC0-1.0"
  },
  {
    "name": "bitcoin-internals",
    "version": "0.7.0",
    "licence": "CC0-1.0"
  },
  {
    "name": "bitcoin-io",
    "version": "0.1.101",
    "licence": "CC0-1.0"
  },
  {
    "name": "bitcoin_hashes",
    "version": "0.14.101",
    "licence": "CC0-1.0"
  },
  {
    "name": "bitflags",
    "version": "1.3.2",
    "licence": "MIT/Apache-2.0"
  },
  {
    "name": "bitflags",
    "version": "2.13.2",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "bitvec",
    "version": "1.1.1",
    "licence": "MIT"
  },
  {
    "name": "blake3",
    "version": "1.8.7",
    "licence": "CC0-1.0 OR Apache-2.0 OR Apache-2.0 WITH LLVM-exception"
  },
  {
    "name": "block-buffer",
    "version": "0.10.4",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "block-buffer",
    "version": "0.12.1",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "block-padding",
    "version": "0.3.3",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "blst",
    "version": "0.3.17",
    "licence": "Apache-2.0"
  },
  {
    "name": "borsh",
    "version": "1.8.1",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "borsh-derive",
    "version": "1.8.1",
    "licence": "Apache-2.0"
  },
  {
    "name": "brotli",
    "version": "8.0.4",
    "licence": "BSD-3-Clause AND MIT"
  },
  {
    "name": "brotli-decompressor",
    "version": "5.0.3",
    "licence": "BSD-3-Clause/MIT"
  },
  {
    "name": "bs58",
    "version": "0.5.1",
    "licence": "MIT/Apache-2.0"
  },
  {
    "name": "byte-slice-cast",
    "version": "1.2.3",
    "licence": "MIT"
  },
  {
    "name": "bytecount",
    "version": "0.6.9",
    "licence": "Apache-2.0/MIT"
  },
  {
    "name": "bytemuck",
    "version": "1.25.2",
    "licence": "Zlib OR Apache-2.0 OR MIT"
  },
  {
    "name": "byteorder",
    "version": "1.5.0",
    "licence": "Unlicense OR MIT"
  },
  {
    "name": "byteorder",
    "version": "1.5.1",
    "licence": "Unlicense OR MIT"
  },
  {
    "name": "byteorder-lite",
    "version": "0.1.0",
    "licence": "Unlicense OR MIT"
  },
  {
    "name": "bytes",
    "version": "1.12.1",
    "licence": "MIT"
  },
  {
    "name": "bytes",
    "version": "1.12.2",
    "licence": "MIT"
  },
  {
    "name": "c-kzg",
    "version": "2.1.8",
    "licence": "Apache-2.0"
  },
  {
    "name": "camino",
    "version": "1.2.6",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "cap-primitives",
    "version": "3.4.6",
    "licence": "Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT"
  },
  {
    "name": "cap-std",
    "version": "3.4.6",
    "licence": "Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT"
  },
  {
    "name": "cargo-platform",
    "version": "0.1.9",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "cargo_metadata",
    "version": "0.19.2",
    "licence": "MIT"
  },
  {
    "name": "cbc",
    "version": "0.1.2",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "cfb",
    "version": "0.7.3",
    "licence": "MIT"
  },
  {
    "name": "cfg-if",
    "version": "1.0.5",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "chacha20",
    "version": "0.10.2",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "chacha20",
    "version": "0.9.1",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "chacha20poly1305",
    "version": "0.10.1",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "chacha20poly1305",
    "version": "0.11.0",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "chrono",
    "version": "0.4.45",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "cipher",
    "version": "0.4.4",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "cipher",
    "version": "0.5.2",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "clipboard-win",
    "version": "5.4.3",
    "licence": "BSL-1.0"
  },
  {
    "name": "cmov",
    "version": "0.5.4",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "combine",
    "version": "4.6.9",
    "licence": "MIT"
  },
  {
    "name": "commonware-codec",
    "version": "2026.10.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "commonware-codec-macros",
    "version": "2026.10.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "commonware-cryptography",
    "version": "2026.10.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "commonware-formatting",
    "version": "2026.10.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "commonware-macros",
    "version": "2026.10.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "commonware-macros-impl",
    "version": "2026.10.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "commonware-math",
    "version": "2026.10.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "commonware-parallel",
    "version": "2026.10.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "commonware-utils",
    "version": "2026.10.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "const-hex",
    "version": "1.19.3",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "const-oid",
    "version": "0.10.3",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "const-oid",
    "version": "0.9.6",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "const_format",
    "version": "0.2.37",
    "licence": "Zlib"
  },
  {
    "name": "const_format_proc_macros",
    "version": "0.2.37",
    "licence": "Zlib"
  },
  {
    "name": "constant_time_eq",
    "version": "0.4.2",
    "licence": "CC0-1.0 OR MIT-0 OR Apache-2.0"
  },
  {
    "name": "convert_case",
    "version": "0.10.0",
    "licence": "MIT"
  },
  {
    "name": "cookie",
    "version": "0.18.3",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "core_detect",
    "version": "1.0.0",
    "licence": "MIT/Apache-2.0"
  },
  {
    "name": "cpio",
    "version": "0.4.2",
    "licence": "MIT"
  },
  {
    "name": "cpubits",
    "version": "0.1.1",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "cpufeatures",
    "version": "0.2.17",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "cpufeatures",
    "version": "0.3.1",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "crc",
    "version": "3.4.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "crc-catalog",
    "version": "2.5.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "crc32fast",
    "version": "1.5.6",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "crossbeam-channel",
    "version": "0.5.17",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "crossbeam-utils",
    "version": "0.8.23",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "crunchy",
    "version": "0.2.4",
    "licence": "MIT"
  },
  {
    "name": "crypto-bigint",
    "version": "0.5.5",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "crypto-bigint",
    "version": "0.7.11",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "crypto-common",
    "version": "0.1.6",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "crypto-common",
    "version": "0.1.7",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "crypto-common",
    "version": "0.2.2",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "cssparser",
    "version": "0.36.0",
    "licence": "MPL-2.0"
  },
  {
    "name": "cssparser-macros",
    "version": "0.6.1",
    "licence": "MPL-2.0"
  },
  {
    "name": "ctor",
    "version": "0.8.0",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "ctor-proc-macro",
    "version": "0.0.7",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "ctutils",
    "version": "0.4.8",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "curve25519-dalek",
    "version": "4.1.3",
    "licence": "BSD-3-Clause"
  },
  {
    "name": "curve25519-dalek",
    "version": "5.0.0",
    "licence": "BSD-3-Clause"
  },
  {
    "name": "curve25519-dalek-derive",
    "version": "0.1.1",
    "licence": "MIT/Apache-2.0"
  },
  {
    "name": "darling",
    "version": "0.21.3",
    "licence": "MIT"
  },
  {
    "name": "darling",
    "version": "0.23.0",
    "licence": "MIT"
  },
  {
    "name": "darling",
    "version": "0.24.1",
    "licence": "MIT"
  },
  {
    "name": "darling_core",
    "version": "0.21.3",
    "licence": "MIT"
  },
  {
    "name": "darling_core",
    "version": "0.23.0",
    "licence": "MIT"
  },
  {
    "name": "darling_core",
    "version": "0.24.1",
    "licence": "MIT"
  },
  {
    "name": "darling_macro",
    "version": "0.21.3",
    "licence": "MIT"
  },
  {
    "name": "darling_macro",
    "version": "0.23.0",
    "licence": "MIT"
  },
  {
    "name": "darling_macro",
    "version": "0.24.1",
    "licence": "MIT"
  },
  {
    "name": "dashmap",
    "version": "6.2.1",
    "licence": "MIT"
  },
  {
    "name": "dcap-qvl",
    "version": "0.7.1",
    "licence": "MIT"
  },
  {
    "name": "dcap-qvl-webpki",
    "version": "0.103.15+dcap.1",
    "licence": "ISC"
  },
  {
    "name": "der",
    "version": "0.7.10",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "der",
    "version": "0.8.3",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "der_derive",
    "version": "0.8.0",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "deranged",
    "version": "0.5.9",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "derivative",
    "version": "2.2.0",
    "licence": "MIT/Apache-2.0"
  },
  {
    "name": "derive-where",
    "version": "1.7.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "derive_arbitrary",
    "version": "1.5.0",
    "licence": null
  },
  {
    "name": "derive_more",
    "version": "1.0.0",
    "licence": "MIT"
  },
  {
    "name": "derive_more",
    "version": "2.1.1",
    "licence": "MIT"
  },
  {
    "name": "derive_more-impl",
    "version": "1.0.0",
    "licence": "MIT"
  },
  {
    "name": "derive_more-impl",
    "version": "2.1.1",
    "licence": "MIT"
  },
  {
    "name": "digest",
    "version": "0.10.7",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "digest",
    "version": "0.11.3",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "digest",
    "version": "0.9.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "dirs",
    "version": "6.0.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "dirs-next",
    "version": "2.0.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "dirs-sys",
    "version": "0.5.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "dirs-sys-next",
    "version": "0.1.2",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "displaydoc",
    "version": "0.2.7",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "dom_query",
    "version": "0.27.0",
    "licence": "MIT"
  },
  {
    "name": "dpi",
    "version": "0.1.2",
    "licence": "Apache-2.0 AND MIT"
  },
  {
    "name": "dtoa",
    "version": "1.0.11",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "dtoa-short",
    "version": "0.3.5",
    "licence": "MPL-2.0"
  },
  {
    "name": "dtor",
    "version": "0.3.0",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "dtor-proc-macro",
    "version": "0.0.6",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "dunce",
    "version": "1.0.5",
    "licence": "CC0-1.0 OR MIT-0 OR Apache-2.0"
  },
  {
    "name": "dyn-clone",
    "version": "1.0.20",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "ecb",
    "version": "0.1.2",
    "licence": "MIT"
  },
  {
    "name": "ecdsa",
    "version": "0.16.9",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "ecdsa",
    "version": "0.17.0",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "ed25519",
    "version": "2.2.3",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "ed25519-dalek",
    "version": "2.2.0",
    "licence": "BSD-3-Clause"
  },
  {
    "name": "educe",
    "version": "0.6.0",
    "licence": "MIT"
  },
  {
    "name": "either",
    "version": "1.19.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "elliptic-curve",
    "version": "0.13.8",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "elliptic-curve",
    "version": "0.14.3",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "encoding_rs",
    "version": "0.8.35",
    "licence": "(Apache-2.0 OR MIT) AND BSD-3-Clause"
  },
  {
    "name": "enum-ordinalize",
    "version": "4.4.2",
    "licence": "MIT"
  },
  {
    "name": "enum-ordinalize-derive",
    "version": "4.4.2",
    "licence": "MIT"
  },
  {
    "name": "equivalent",
    "version": "1.0.3",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "erased-serde",
    "version": "0.4.11",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "error-code",
    "version": "3.4.0",
    "licence": "BSL-1.0"
  },
  {
    "name": "fallible-iterator",
    "version": "0.3.0",
    "licence": "MIT/Apache-2.0"
  },
  {
    "name": "fallible-streaming-iterator",
    "version": "0.1.9",
    "licence": "MIT/Apache-2.0"
  },
  {
    "name": "fastrand",
    "version": "2.5.0",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "fastrlp",
    "version": "0.3.1",
    "licence": "MPL-2.0"
  },
  {
    "name": "fastrlp",
    "version": "0.4.0",
    "licence": "MPL-2.0"
  },
  {
    "name": "fax",
    "version": "0.2.7",
    "licence": "MIT"
  },
  {
    "name": "fdeflate",
    "version": "0.3.7",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "ff",
    "version": "0.13.1",
    "licence": "MIT/Apache-2.0"
  },
  {
    "name": "ff",
    "version": "0.14.0",
    "licence": "MIT/Apache-2.0"
  },
  {
    "name": "fiat-crypto",
    "version": "0.2.9",
    "licence": "MIT OR Apache-2.0 OR BSD-1-Clause"
  },
  {
    "name": "fiat-crypto",
    "version": "0.3.0",
    "licence": "MIT OR Apache-2.0 OR BSD-1-Clause"
  },
  {
    "name": "filetime",
    "version": "0.2.30",
    "licence": "MIT/Apache-2.0"
  },
  {
    "name": "fixed-cache",
    "version": "0.1.11",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "fixed-hash",
    "version": "0.8.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "fixedbitset",
    "version": "0.5.9",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "flagset",
    "version": "0.4.7",
    "licence": "Apache-2.0"
  },
  {
    "name": "flate2",
    "version": "1.1.11",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "fnv",
    "version": "1.0.7",
    "licence": "Apache-2.0 / MIT"
  },
  {
    "name": "foldhash",
    "version": "0.2.0",
    "licence": "Zlib"
  },
  {
    "name": "form_urlencoded",
    "version": "1.2.2",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "form_urlencoded",
    "version": "1.2.3",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "fs-set-times",
    "version": "0.20.4",
    "licence": "Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT"
  },
  {
    "name": "funty",
    "version": "2.0.0",
    "licence": "MIT"
  },
  {
    "name": "futures",
    "version": "0.3.34",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "futures-channel",
    "version": "0.3.34",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "futures-core",
    "version": "0.3.34",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "futures-executor",
    "version": "0.3.34",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "futures-io",
    "version": "0.3.34",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "futures-macro",
    "version": "0.3.34",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "futures-sink",
    "version": "0.3.34",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "futures-task",
    "version": "0.3.34",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "futures-util",
    "version": "0.3.34",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "futures-utils-wasm",
    "version": "0.1.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "generic-array",
    "version": "0.14.7",
    "licence": "MIT"
  },
  {
    "name": "generic-array",
    "version": "0.14.9",
    "licence": "MIT"
  },
  {
    "name": "getrandom",
    "version": "0.2.17",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "getrandom",
    "version": "0.3.4",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "getrandom",
    "version": "0.4.3",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "glob",
    "version": "0.3.4",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "global-hotkey",
    "version": "0.8.0",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "group",
    "version": "0.13.0",
    "licence": "MIT/Apache-2.0"
  },
  {
    "name": "group",
    "version": "0.14.0",
    "licence": "MIT/Apache-2.0"
  },
  {
    "name": "half",
    "version": "2.7.1",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "hashbrown",
    "version": "0.12.3",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "hashbrown",
    "version": "0.14.5",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "hashbrown",
    "version": "0.17.1",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "hashbrown",
    "version": "0.17.2",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "hashlink",
    "version": "0.9.1",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "heck",
    "version": "0.5.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "hex",
    "version": "0.4.3",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "hex-conservative",
    "version": "0.2.3",
    "licence": "CC0-1.0"
  },
  {
    "name": "hex-conservative",
    "version": "1.3.0",
    "licence": "CC0-1.0"
  },
  {
    "name": "hkdf",
    "version": "0.13.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "hmac",
    "version": "0.12.1",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "hmac",
    "version": "0.13.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "html5ever",
    "version": "0.38.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "http",
    "version": "1.5.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "http",
    "version": "1.6.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "http-body",
    "version": "1.1.0",
    "licence": "MIT"
  },
  {
    "name": "http-body-util",
    "version": "0.1.5",
    "licence": "MIT"
  },
  {
    "name": "httparse",
    "version": "1.10.1",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "httpdate",
    "version": "1.0.3",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "hybrid-array",
    "version": "0.4.15",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "hyper",
    "version": "1.12.0",
    "licence": "MIT"
  },
  {
    "name": "hyper",
    "version": "1.13.0",
    "licence": "MIT"
  },
  {
    "name": "hyper-rustls",
    "version": "0.27.10",
    "licence": "Apache-2.0 OR ISC OR MIT"
  },
  {
    "name": "hyper-util",
    "version": "0.1.21",
    "licence": "MIT"
  },
  {
    "name": "ico",
    "version": "0.5.0",
    "licence": "MIT"
  },
  {
    "name": "icu_collections",
    "version": "2.1.1",
    "licence": "Unicode-3.0"
  },
  {
    "name": "icu_collections",
    "version": "2.4.0",
    "licence": "Unicode-3.0"
  },
  {
    "name": "icu_locale_core",
    "version": "2.1.1",
    "licence": "Unicode-3.0"
  },
  {
    "name": "icu_locale_core",
    "version": "2.4.0",
    "licence": "Unicode-3.0"
  },
  {
    "name": "icu_normalizer",
    "version": "2.1.1",
    "licence": "Unicode-3.0"
  },
  {
    "name": "icu_normalizer",
    "version": "2.4.0",
    "licence": "Unicode-3.0"
  },
  {
    "name": "icu_normalizer_data",
    "version": "2.1.1",
    "licence": "Unicode-3.0"
  },
  {
    "name": "icu_normalizer_data",
    "version": "2.4.0",
    "licence": "Unicode-3.0"
  },
  {
    "name": "icu_properties",
    "version": "2.1.2",
    "licence": "Unicode-3.0"
  },
  {
    "name": "icu_properties",
    "version": "2.4.0",
    "licence": "Unicode-3.0"
  },
  {
    "name": "icu_properties_data",
    "version": "2.1.2",
    "licence": "Unicode-3.0"
  },
  {
    "name": "icu_properties_data",
    "version": "2.4.0",
    "licence": "Unicode-3.0"
  },
  {
    "name": "icu_provider",
    "version": "2.1.1",
    "licence": "Unicode-3.0"
  },
  {
    "name": "icu_provider",
    "version": "2.4.0",
    "licence": "Unicode-3.0"
  },
  {
    "name": "ident_case",
    "version": "1.0.1",
    "licence": "MIT/Apache-2.0"
  },
  {
    "name": "idna",
    "version": "1.1.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "idna_adapter",
    "version": "1.2.1",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "idna_adapter",
    "version": "1.2.2",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "image",
    "version": "0.25.9",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "impl-codec",
    "version": "0.6.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "impl-trait-for-tuples",
    "version": "0.2.3",
    "licence": "Apache-2.0/MIT"
  },
  {
    "name": "indexmap",
    "version": "1.9.3",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "indexmap",
    "version": "2.14.2",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "infer",
    "version": "0.19.0",
    "licence": "MIT"
  },
  {
    "name": "inout",
    "version": "0.1.4",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "inout",
    "version": "0.2.6",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "instant",
    "version": "0.1.13",
    "licence": "BSD-3-Clause"
  },
  {
    "name": "io-extras",
    "version": "0.18.4",
    "licence": "Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT"
  },
  {
    "name": "io-lifetimes",
    "version": "2.0.4",
    "licence": "Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT"
  },
  {
    "name": "ipnet",
    "version": "2.12.2",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "ipnet",
    "version": "2.12.3",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "itertools",
    "version": "0.10.5",
    "licence": "MIT/Apache-2.0"
  },
  {
    "name": "itertools",
    "version": "0.13.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "itertools",
    "version": "0.14.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "itoa",
    "version": "1.0.19",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "jiff",
    "version": "0.2.43",
    "licence": "Unlicense OR MIT"
  },
  {
    "name": "jiff-core",
    "version": "0.1.5",
    "licence": "Unlicense OR MIT"
  },
  {
    "name": "jiff-static",
    "version": "0.2.43",
    "licence": null
  },
  {
    "name": "jiff-tzdb",
    "version": "0.1.9",
    "licence": null
  },
  {
    "name": "jiff-tzdb-platform",
    "version": "0.1.3",
    "licence": "Unlicense OR MIT"
  },
  {
    "name": "jni",
    "version": "0.22.4",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "jni-macros",
    "version": "0.22.4",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "jni-sys",
    "version": "0.4.1",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "jni-sys-macros",
    "version": "0.4.1",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "json-patch",
    "version": "3.0.1",
    "licence": "MIT/Apache-2.0"
  },
  {
    "name": "jsonptr",
    "version": "0.6.3",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "k256",
    "version": "0.13.4",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "keccak",
    "version": "0.2.2",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "keccak-asm",
    "version": "0.1.9",
    "licence": "BSD-3-Clause"
  },
  {
    "name": "keyboard-types",
    "version": "0.7.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "konst",
    "version": "0.2.20",
    "licence": "Zlib"
  },
  {
    "name": "konst_macro_rules",
    "version": "0.2.19",
    "licence": "Zlib"
  },
  {
    "name": "libc",
    "version": "0.2.191",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "libm",
    "version": "0.2.16",
    "licence": "MIT"
  },
  {
    "name": "libsqlite3-sys",
    "version": "0.30.1",
    "licence": "MIT"
  },
  {
    "name": "litemap",
    "version": "0.8.3",
    "licence": "Unicode-3.0"
  },
  {
    "name": "lock_api",
    "version": "0.4.14",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "log",
    "version": "0.4.35",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "lopdf",
    "version": "0.38.0",
    "licence": "MIT"
  },
  {
    "name": "lru",
    "version": "0.18.5",
    "licence": "MIT"
  },
  {
    "name": "lru-slab",
    "version": "0.1.3",
    "licence": "MIT OR Apache-2.0 OR Zlib"
  },
  {
    "name": "macro-string",
    "version": "0.2.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "markup5ever",
    "version": "0.38.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "matchit",
    "version": "0.8.4",
    "licence": "MIT AND BSD-3-Clause"
  },
  {
    "name": "maybe-owned",
    "version": "0.3.4",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "md-5",
    "version": "0.10.6",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "memchr",
    "version": "2.8.3",
    "licence": "Unlicense OR MIT"
  },
  {
    "name": "mime",
    "version": "0.3.18",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "minisign-verify",
    "version": "0.2.5",
    "licence": "MIT"
  },
  {
    "name": "miniz_oxide",
    "version": "0.8.9",
    "licence": "MIT OR Zlib OR Apache-2.0"
  },
  {
    "name": "miniz_oxide",
    "version": "0.9.1",
    "licence": "MIT OR Zlib OR Apache-2.0"
  },
  {
    "name": "mio",
    "version": "1.2.5",
    "licence": "MIT"
  },
  {
    "name": "moxcms",
    "version": "0.7.11",
    "licence": "BSD-3-Clause OR Apache-2.0"
  },
  {
    "name": "mpp",
    "version": "0.20.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "muda",
    "version": "0.19.3",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "new_debug_unreachable",
    "version": "1.0.6",
    "licence": "MIT"
  },
  {
    "name": "nom",
    "version": "8.0.0",
    "licence": "MIT"
  },
  {
    "name": "nom_locate",
    "version": "5.0.0",
    "licence": "MIT"
  },
  {
    "name": "nonmax",
    "version": "0.5.5",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "notify",
    "version": "7.0.0",
    "licence": "CC0-1.0"
  },
  {
    "name": "notify-types",
    "version": "1.0.1",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "num",
    "version": "0.4.3",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "num-bigint",
    "version": "0.4.8",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "num-complex",
    "version": "0.4.6",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "num-conv",
    "version": "0.1.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "num-conv",
    "version": "0.2.2",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "num-integer",
    "version": "0.1.47",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "num-iter",
    "version": "0.1.46",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "num-rational",
    "version": "0.4.2",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "num-traits",
    "version": "0.2.19",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "num_cpus",
    "version": "1.17.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "num_enum",
    "version": "0.7.6",
    "licence": "BSD-3-Clause OR MIT OR Apache-2.0"
  },
  {
    "name": "num_enum_derive",
    "version": "0.7.6",
    "licence": "BSD-3-Clause OR MIT OR Apache-2.0"
  },
  {
    "name": "nybbles",
    "version": "0.4.9",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "once_cell",
    "version": "1.21.4",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "opaque-debug",
    "version": "0.3.1",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "open",
    "version": "5.4.5",
    "licence": "MIT"
  },
  {
    "name": "option-ext",
    "version": "0.2.0",
    "licence": "MPL-2.0"
  },
  {
    "name": "p256",
    "version": "0.13.2",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "p256",
    "version": "0.14.0",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "p384",
    "version": "0.14.0",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "parity-scale-codec",
    "version": "3.7.5",
    "licence": "Apache-2.0"
  },
  {
    "name": "parity-scale-codec-derive",
    "version": "3.7.5",
    "licence": "Apache-2.0"
  },
  {
    "name": "parking_lot",
    "version": "0.12.5",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "parking_lot_core",
    "version": "0.9.12",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "paste",
    "version": "1.0.15",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "pbkdf2",
    "version": "0.12.2",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "pem",
    "version": "4.0.0",
    "licence": "MIT"
  },
  {
    "name": "pem-rfc7468",
    "version": "0.7.0",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "percent-encoding",
    "version": "2.3.2",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "phf",
    "version": "0.13.1",
    "licence": "MIT"
  },
  {
    "name": "phf",
    "version": "0.14.0",
    "licence": "MIT"
  },
  {
    "name": "phf_generator",
    "version": "0.13.1",
    "licence": "MIT"
  },
  {
    "name": "phf_generator",
    "version": "0.14.0",
    "licence": "MIT"
  },
  {
    "name": "phf_macros",
    "version": "0.13.1",
    "licence": "MIT"
  },
  {
    "name": "phf_macros",
    "version": "0.14.0",
    "licence": "MIT"
  },
  {
    "name": "phf_shared",
    "version": "0.13.1",
    "licence": "MIT"
  },
  {
    "name": "phf_shared",
    "version": "0.14.0",
    "licence": "MIT"
  },
  {
    "name": "pin-project",
    "version": "1.1.13",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "pin-project-internal",
    "version": "1.1.13",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "pin-project-lite",
    "version": "0.2.17",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "pin-project-lite",
    "version": "0.2.18",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "pkcs8",
    "version": "0.10.2",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "plist",
    "version": "1.8.0",
    "licence": "MIT"
  },
  {
    "name": "png",
    "version": "0.17.16",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "png",
    "version": "0.18.1",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "poly1305",
    "version": "0.8.0",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "poly1305",
    "version": "0.9.1",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "potential_utf",
    "version": "0.1.6",
    "licence": "Unicode-3.0"
  },
  {
    "name": "powerfmt",
    "version": "0.2.1",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "ppv-lite86",
    "version": "0.2.21",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "precomputed-hash",
    "version": "0.1.1",
    "licence": "MIT"
  },
  {
    "name": "primefield",
    "version": "0.14.0",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "primeorder",
    "version": "0.13.6",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "primeorder",
    "version": "0.14.0",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "primitive-types",
    "version": "0.12.2",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "proc-macro-crate",
    "version": "3.5.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "proc-macro-error-attr3",
    "version": "3.0.1",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "proc-macro-error3",
    "version": "3.0.1",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "proc-macro2",
    "version": "1.0.107",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "proptest",
    "version": "1.12.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "pxfm",
    "version": "0.1.30",
    "licence": "BSD-3-Clause OR Apache-2.0"
  },
  {
    "name": "quick-error",
    "version": "2.0.1",
    "licence": "MIT/Apache-2.0"
  },
  {
    "name": "quick-xml",
    "version": "0.38.4",
    "licence": "MIT"
  },
  {
    "name": "quinn",
    "version": "0.11.12",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "quinn-proto",
    "version": "0.11.19",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "quinn-udp",
    "version": "0.5.16",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "quote",
    "version": "1.0.47",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "radium",
    "version": "0.7.0",
    "licence": "MIT"
  },
  {
    "name": "rand",
    "version": "0.10.3",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "rand",
    "version": "0.10.4",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "rand",
    "version": "0.8.8",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "rand",
    "version": "0.9.5",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "rand_chacha",
    "version": "0.10.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "rand_chacha",
    "version": "0.3.1",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "rand_chacha",
    "version": "0.9.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "rand_core",
    "version": "0.10.1",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "rand_core",
    "version": "0.6.4",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "rand_core",
    "version": "0.9.5",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "rand_pcg",
    "version": "0.10.2",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "rand_pcg",
    "version": "0.10.3",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "rand_xorshift",
    "version": "0.5.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "rangemap",
    "version": "1.9.0",
    "licence": "MIT/Apache-2.0"
  },
  {
    "name": "rapidhash",
    "version": "4.5.1",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "raw-window-handle",
    "version": "0.6.2",
    "licence": "MIT OR Apache-2.0 OR Zlib"
  },
  {
    "name": "ref-cast",
    "version": "1.0.27",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "ref-cast-impl",
    "version": "1.0.27",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "regex",
    "version": "1.13.2",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "regex-automata",
    "version": "0.4.19",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "regex-syntax",
    "version": "0.8.11",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "regex-syntax",
    "version": "0.8.12",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "reqwest",
    "version": "0.12.28",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "reqwest",
    "version": "0.13.5",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "revm",
    "version": "42.0.1",
    "licence": "MIT"
  },
  {
    "name": "revm-bytecode",
    "version": "42.0.0",
    "licence": "MIT"
  },
  {
    "name": "revm-context",
    "version": "42.0.0",
    "licence": "MIT"
  },
  {
    "name": "revm-context-interface",
    "version": "42.0.0",
    "licence": "MIT"
  },
  {
    "name": "revm-database",
    "version": "42.0.0",
    "licence": "MIT"
  },
  {
    "name": "revm-database-interface",
    "version": "42.0.0",
    "licence": "MIT"
  },
  {
    "name": "revm-handler",
    "version": "42.0.1",
    "licence": "MIT"
  },
  {
    "name": "revm-inspector",
    "version": "42.0.1",
    "licence": "MIT"
  },
  {
    "name": "revm-interpreter",
    "version": "42.0.0",
    "licence": "MIT"
  },
  {
    "name": "revm-precompile",
    "version": "42.0.1",
    "licence": "MIT"
  },
  {
    "name": "revm-primitives",
    "version": "42.0.0",
    "licence": "MIT"
  },
  {
    "name": "revm-state",
    "version": "42.0.0",
    "licence": "MIT"
  },
  {
    "name": "rfc6979",
    "version": "0.4.0",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "rfc6979",
    "version": "0.6.0",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "rfd",
    "version": "0.16.1",
    "licence": "MIT"
  },
  {
    "name": "ring",
    "version": "0.17.14",
    "licence": "Apache-2.0 AND ISC"
  },
  {
    "name": "ripemd",
    "version": "0.2.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "rlp",
    "version": "0.5.2",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "ruint",
    "version": "1.21.1",
    "licence": "MIT"
  },
  {
    "name": "ruint-macro",
    "version": "1.2.1",
    "licence": "MIT"
  },
  {
    "name": "rusqlite",
    "version": "0.32.1",
    "licence": "MIT"
  },
  {
    "name": "rustc-hash",
    "version": "2.1.3",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "rustc-hex",
    "version": "2.1.0",
    "licence": "MIT/Apache-2.0"
  },
  {
    "name": "rustls",
    "version": "0.23.46",
    "licence": "Apache-2.0 OR ISC OR MIT"
  },
  {
    "name": "rustls-pki-types",
    "version": "1.16.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "rustls-platform-verifier",
    "version": "0.7.1",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "rustls-webpki",
    "version": "0.103.17",
    "licence": "ISC"
  },
  {
    "name": "rustversion",
    "version": "1.0.23",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "ryu",
    "version": "1.0.23",
    "licence": "Apache-2.0 OR BSL-1.0"
  },
  {
    "name": "ryu-js",
    "version": "1.0.3",
    "licence": "Apache-2.0 OR BSL-1.0"
  },
  {
    "name": "same-file",
    "version": "1.0.6",
    "licence": "Unlicense/MIT"
  },
  {
    "name": "scale-info",
    "version": "2.11.6",
    "licence": "Apache-2.0"
  },
  {
    "name": "scale-info-derive",
    "version": "2.11.6",
    "licence": "Apache-2.0"
  },
  {
    "name": "schemars",
    "version": "0.8.22",
    "licence": "MIT"
  },
  {
    "name": "schemars",
    "version": "0.9.0",
    "licence": "MIT"
  },
  {
    "name": "schemars",
    "version": "1.2.3",
    "licence": "MIT"
  },
  {
    "name": "schemars_derive",
    "version": "0.8.22",
    "licence": "MIT"
  },
  {
    "name": "scopeguard",
    "version": "1.2.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "sec1",
    "version": "0.7.3",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "sec1",
    "version": "0.8.1",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "secp256k1",
    "version": "0.30.0",
    "licence": "CC0-1.0"
  },
  {
    "name": "secp256k1",
    "version": "0.31.1",
    "licence": "CC0-1.0"
  },
  {
    "name": "secp256k1-sys",
    "version": "0.10.1",
    "licence": "CC0-1.0"
  },
  {
    "name": "secp256k1-sys",
    "version": "0.11.0",
    "licence": "CC0-1.0"
  },
  {
    "name": "selectors",
    "version": "0.36.1",
    "licence": "MPL-2.0"
  },
  {
    "name": "semver",
    "version": "1.0.28",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "serde",
    "version": "1.0.229",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "serde-human-bytes",
    "version": "0.1.3",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "serde-untagged",
    "version": "0.1.9",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "serde_core",
    "version": "1.0.229",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "serde_derive",
    "version": "1.0.229",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "serde_derive_internals",
    "version": "0.29.1",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "serde_json",
    "version": "1.0.154",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "serde_json_canonicalizer",
    "version": "0.3.2",
    "licence": "MIT"
  },
  {
    "name": "serde_path_to_error",
    "version": "0.1.20",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "serde_repr",
    "version": "0.1.21",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "serde_spanned",
    "version": "1.1.3",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "serde_urlencoded",
    "version": "0.7.1",
    "licence": "MIT/Apache-2.0"
  },
  {
    "name": "serde_with",
    "version": "3.17.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "serde_with",
    "version": "3.24.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "serde_with_macros",
    "version": "3.17.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "serde_with_macros",
    "version": "3.24.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "serdect",
    "version": "0.2.0",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "serialize-to-javascript",
    "version": "0.1.2",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "serialize-to-javascript-impl",
    "version": "0.1.2",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "servo_arc",
    "version": "0.4.3",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "sha2",
    "version": "0.10.9",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "sha2",
    "version": "0.11.1",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "sha3",
    "version": "0.11.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "sha3-asm",
    "version": "0.1.9",
    "licence": "BSD-3-Clause"
  },
  {
    "name": "signature",
    "version": "2.2.0",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "signature",
    "version": "3.0.0",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "simd-adler32",
    "version": "0.3.10",
    "licence": "MIT"
  },
  {
    "name": "simd_cesu8",
    "version": "1.2.0",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "simdutf8",
    "version": "0.1.5",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "siphasher",
    "version": "1.0.4",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "slab",
    "version": "0.4.12",
    "licence": "MIT"
  },
  {
    "name": "smallvec",
    "version": "1.16.5",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "smallvec",
    "version": "1.16.6",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "socket2",
    "version": "0.6.5",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "softbuffer",
    "version": "0.4.8",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "spki",
    "version": "0.7.3",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "spki",
    "version": "0.8.1",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "stable_deref_trait",
    "version": "1.2.1",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "static_assertions",
    "version": "1.1.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "string_cache",
    "version": "0.9.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "stringprep",
    "version": "0.1.5",
    "licence": "MIT/Apache-2.0"
  },
  {
    "name": "strsim",
    "version": "0.11.1",
    "licence": "MIT"
  },
  {
    "name": "subtle",
    "version": "2.6.1",
    "licence": "BSD-3-Clause"
  },
  {
    "name": "syn",
    "version": "1.0.109",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "syn",
    "version": "2.0.119",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "syn",
    "version": "3.0.10",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "syn-solidity",
    "version": "1.7.3",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "sync_wrapper",
    "version": "1.0.2",
    "licence": "Apache-2.0"
  },
  {
    "name": "synstructure",
    "version": "0.14.0",
    "licence": "MIT"
  },
  {
    "name": "tao",
    "version": "0.35.3",
    "licence": "Apache-2.0"
  },
  {
    "name": "tap",
    "version": "1.0.1",
    "licence": "MIT"
  },
  {
    "name": "tauri",
    "version": "2.11.6",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "tauri-codegen",
    "version": "2.6.3",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "tauri-macros",
    "version": "2.6.3",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "tauri-plugin-clipboard-manager",
    "version": "2.3.3",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "tauri-plugin-dialog",
    "version": "2.7.3",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "tauri-plugin-fs",
    "version": "2.5.2",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "tauri-plugin-global-shortcut",
    "version": "2.3.2",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "tauri-plugin-opener",
    "version": "2.5.5",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "tauri-plugin-single-instance",
    "version": "2.4.5",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "tauri-plugin-updater",
    "version": "2.12.0",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "tauri-runtime",
    "version": "2.11.3",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "tauri-runtime-wry",
    "version": "2.11.4",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "tauri-utils",
    "version": "2.9.3",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "tempfile",
    "version": "3.27.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "tempo-alloy",
    "version": "1.11.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "tempo-chainspec",
    "version": "1.11.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "tempo-contracts",
    "version": "1.11.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "tempo-hardfork",
    "version": "1.11.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "tempo-primitives",
    "version": "1.11.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "tendril",
    "version": "0.5.1",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "thiserror",
    "version": "1.0.69",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "thiserror",
    "version": "2.0.21",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "thiserror-impl",
    "version": "1.0.69",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "thiserror-impl",
    "version": "2.0.21",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "threadpool",
    "version": "1.8.1",
    "licence": "MIT/Apache-2.0"
  },
  {
    "name": "tiff",
    "version": "0.10.3",
    "licence": "MIT"
  },
  {
    "name": "time",
    "version": "0.3.45",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "time",
    "version": "0.3.55",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "time-core",
    "version": "0.1.7",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "time-core",
    "version": "0.1.9",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "time-macros",
    "version": "0.2.25",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "time-macros",
    "version": "0.2.32",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "tiny-keccak",
    "version": "2.0.2",
    "licence": "CC0-1.0"
  },
  {
    "name": "tinystr",
    "version": "0.8.5",
    "licence": "Unicode-3.0"
  },
  {
    "name": "tinyvec",
    "version": "1.13.3",
    "licence": "Zlib OR Apache-2.0 OR MIT"
  },
  {
    "name": "tokio",
    "version": "1.54.1",
    "licence": "MIT"
  },
  {
    "name": "tokio-macros",
    "version": "2.7.2",
    "licence": "MIT"
  },
  {
    "name": "tokio-rustls",
    "version": "0.26.6",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "tokio-stream",
    "version": "0.1.19",
    "licence": "MIT"
  },
  {
    "name": "tokio-util",
    "version": "0.7.20",
    "licence": "MIT"
  },
  {
    "name": "toml",
    "version": "1.2.1+spec-1.1.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "toml",
    "version": "1.2.3+spec-1.1.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "toml_datetime",
    "version": "1.1.3+spec-1.1.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "toml_edit",
    "version": "0.25.19+spec-1.1.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "toml_parser",
    "version": "1.1.5+spec-1.1.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "toml_parser",
    "version": "1.1.7+spec-1.1.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "toml_writer",
    "version": "1.2.0+spec-1.1.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "tower",
    "version": "0.5.3",
    "licence": "MIT"
  },
  {
    "name": "tower-http",
    "version": "0.6.11",
    "licence": "MIT"
  },
  {
    "name": "tower-layer",
    "version": "0.3.3",
    "licence": "MIT"
  },
  {
    "name": "tower-service",
    "version": "0.3.3",
    "licence": "MIT"
  },
  {
    "name": "tracing",
    "version": "0.1.44",
    "licence": "MIT"
  },
  {
    "name": "tracing-attributes",
    "version": "0.1.31",
    "licence": "MIT"
  },
  {
    "name": "tracing-core",
    "version": "0.1.36",
    "licence": "MIT"
  },
  {
    "name": "tray-icon",
    "version": "0.24.2",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "try-lock",
    "version": "0.2.5",
    "licence": "MIT"
  },
  {
    "name": "ttf-parser",
    "version": "0.25.1",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "typeid",
    "version": "1.0.3",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "typenum",
    "version": "1.20.1",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "uint",
    "version": "0.9.5",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "unarray",
    "version": "0.1.4",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "unic-char-property",
    "version": "0.9.0",
    "licence": "MIT/Apache-2.0"
  },
  {
    "name": "unic-char-range",
    "version": "0.9.0",
    "licence": "MIT/Apache-2.0"
  },
  {
    "name": "unic-common",
    "version": "0.9.0",
    "licence": "MIT/Apache-2.0"
  },
  {
    "name": "unic-ucd-ident",
    "version": "0.9.0",
    "licence": "MIT/Apache-2.0"
  },
  {
    "name": "unic-ucd-version",
    "version": "0.9.0",
    "licence": "MIT/Apache-2.0"
  },
  {
    "name": "unicode-bidi",
    "version": "0.3.18",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "unicode-ident",
    "version": "1.0.27",
    "licence": "(MIT OR Apache-2.0) AND Unicode-3.0"
  },
  {
    "name": "unicode-normalization",
    "version": "0.1.26",
    "licence": "(MIT OR Apache-2.0) AND Unicode-3.0"
  },
  {
    "name": "unicode-properties",
    "version": "0.1.5",
    "licence": "(MIT OR Apache-2.0) AND Unicode-3.0"
  },
  {
    "name": "unicode-segmentation",
    "version": "1.13.3",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "unicode-xid",
    "version": "0.2.6",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "universal-hash",
    "version": "0.5.1",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "universal-hash",
    "version": "0.6.1",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "untrusted",
    "version": "0.7.1",
    "licence": "ISC"
  },
  {
    "name": "untrusted",
    "version": "0.9.0",
    "licence": "ISC"
  },
  {
    "name": "url",
    "version": "2.5.8",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "url",
    "version": "2.5.9",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "urlencoding",
    "version": "2.1.3",
    "licence": "MIT"
  },
  {
    "name": "urlpattern",
    "version": "0.3.0",
    "licence": "MIT"
  },
  {
    "name": "utf8_iter",
    "version": "1.1.0",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "utf_types",
    "version": "1.0.0",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "uuid",
    "version": "1.26.1",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "uuid",
    "version": "1.29.2",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "valuable",
    "version": "0.1.1",
    "licence": "MIT"
  },
  {
    "name": "walkdir",
    "version": "2.5.1",
    "licence": "Unlicense/MIT"
  },
  {
    "name": "want",
    "version": "0.3.2",
    "licence": "MIT"
  },
  {
    "name": "web_atoms",
    "version": "0.2.6",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "webpki-roots",
    "version": "1.0.12",
    "licence": "CDLA-Permissive-2.0"
  },
  {
    "name": "webview2-com",
    "version": "0.38.2",
    "licence": "MIT"
  },
  {
    "name": "webview2-com-macros",
    "version": "0.8.1",
    "licence": "MIT"
  },
  {
    "name": "webview2-com-sys",
    "version": "0.38.2",
    "licence": "MIT"
  },
  {
    "name": "weezl",
    "version": "0.1.12",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "winapi",
    "version": "0.3.9",
    "licence": "MIT/Apache-2.0"
  },
  {
    "name": "winapi-util",
    "version": "0.1.11",
    "licence": "Unlicense OR MIT"
  },
  {
    "name": "window-vibrancy",
    "version": "0.6.0",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "windows",
    "version": "0.61.3",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "windows-collections",
    "version": "0.2.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "windows-core",
    "version": "0.61.2",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "windows-future",
    "version": "0.2.1",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "windows-implement",
    "version": "0.60.2",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "windows-interface",
    "version": "0.59.3",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "windows-link",
    "version": "0.1.3",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "windows-link",
    "version": "0.101.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "windows-link",
    "version": "0.2.1",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "windows-numerics",
    "version": "0.2.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "windows-registry",
    "version": "0.6.1",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "windows-result",
    "version": "0.3.4",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "windows-result",
    "version": "0.4.1",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "windows-strings",
    "version": "0.4.2",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "windows-strings",
    "version": "0.5.1",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "windows-sys",
    "version": "0.101.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "windows-sys",
    "version": "0.52.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "windows-sys",
    "version": "0.59.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "windows-sys",
    "version": "0.60.2",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "windows-sys",
    "version": "0.61.2",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "windows-targets",
    "version": "0.52.6",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "windows-targets",
    "version": "0.53.5",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "windows-threading",
    "version": "0.1.0",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "windows-version",
    "version": "0.1.7",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "windows_x86_64_msvc",
    "version": "0.52.6",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "windows_x86_64_msvc",
    "version": "0.53.1",
    "licence": "MIT OR Apache-2.0"
  },
  {
    "name": "winnow",
    "version": "1.0.5",
    "licence": "MIT"
  },
  {
    "name": "winx",
    "version": "0.36.5",
    "licence": "Apache-2.0 WITH LLVM-exception"
  },
  {
    "name": "wnaf",
    "version": "0.14.1",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "writeable",
    "version": "0.6.4",
    "licence": "Unicode-3.0"
  },
  {
    "name": "wry",
    "version": "0.55.1",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "wyz",
    "version": "0.5.1",
    "licence": "MIT"
  },
  {
    "name": "x25519-dalek",
    "version": "3.0.0",
    "licence": "BSD-3-Clause"
  },
  {
    "name": "x509-cert",
    "version": "0.3.0",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "yoke",
    "version": "0.8.4",
    "licence": "Unicode-3.0"
  },
  {
    "name": "yoke-derive",
    "version": "0.8.4",
    "licence": "Unicode-3.0"
  },
  {
    "name": "zerocopy",
    "version": "0.8.63",
    "licence": "BSD-2-Clause OR Apache-2.0 OR MIT"
  },
  {
    "name": "zerocopy",
    "version": "0.8.66",
    "licence": "BSD-2-Clause OR Apache-2.0 OR MIT"
  },
  {
    "name": "zerocopy-derive",
    "version": "0.8.63",
    "licence": null
  },
  {
    "name": "zerocopy-derive",
    "version": "0.8.66",
    "licence": "BSD-2-Clause OR Apache-2.0 OR MIT"
  },
  {
    "name": "zerofrom",
    "version": "0.1.8",
    "licence": "Unicode-3.0"
  },
  {
    "name": "zerofrom-derive",
    "version": "0.1.8",
    "licence": "Unicode-3.0"
  },
  {
    "name": "zeroize",
    "version": "1.9.1",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "zeroize",
    "version": "1.9.2",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "zeroize_derive",
    "version": "1.5.0",
    "licence": "Apache-2.0 OR MIT"
  },
  {
    "name": "zerotrie",
    "version": "0.2.5",
    "licence": "Unicode-3.0"
  },
  {
    "name": "zerovec",
    "version": "0.11.9",
    "licence": "Unicode-3.0"
  },
  {
    "name": "zerovec-derive",
    "version": "0.11.7",
    "licence": "Unicode-3.0"
  },
  {
    "name": "zip",
    "version": "4.6.1",
    "licence": "MIT"
  },
  {
    "name": "zlib-rs",
    "version": "0.6.9",
    "licence": "Zlib"
  },
  {
    "name": "zmij",
    "version": "1.0.23",
    "licence": "MIT"
  },
  {
    "name": "zune-core",
    "version": "0.4.12",
    "licence": "MIT OR Apache-2.0 OR Zlib"
  },
  {
    "name": "zune-jpeg",
    "version": "0.4.21",
    "licence": "MIT OR Apache-2.0 OR Zlib"
  }
];
