#!/usr/bin/env python3
"""Points each local model size at its GGUF file on Hugging Face, with the exact size and SHA-256.

Athas downloads that file itself and runs it with its own llama.cpp engine, so the manifest has to
say which file, how big it is and what it hashes to. Edit `SOURCES` to change a file, then run

    python3 scripts/update_local_models.py && python3 scripts/generate_extensions_catalog.py

It asks the Hugging Face API through `curl` (the system Python often has no CA bundle).
"""

import json
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
OFFICIAL = ROOT / "extensions" / "official"

# Model id -> (repository, file). One file each: split GGUFs are not supported.
SOURCES = {
    "qwen3-coder:30b": ("unsloth/Qwen3-Coder-30B-A3B-Instruct-GGUF", "Qwen3-Coder-30B-A3B-Instruct-Q4_K_M.gguf"),
    "qwen2.5-coder:1.5b": ("Qwen/Qwen2.5-Coder-1.5B-Instruct-GGUF", "qwen2.5-coder-1.5b-instruct-q4_k_m.gguf"),
    "qwen2.5-coder:7b": ("Qwen/Qwen2.5-Coder-7B-Instruct-GGUF", "qwen2.5-coder-7b-instruct-q4_k_m.gguf"),
    "qwen2.5-coder:14b": ("Qwen/Qwen2.5-Coder-14B-Instruct-GGUF", "qwen2.5-coder-14b-instruct-q4_k_m.gguf"),
    "qwen2.5-coder:32b": ("Qwen/Qwen2.5-Coder-32B-Instruct-GGUF", "qwen2.5-coder-32b-instruct-q4_k_m.gguf"),
    "qwen3:4b": ("Qwen/Qwen3-4B-GGUF", "Qwen3-4B-Q4_K_M.gguf"),
    "qwen3:8b": ("Qwen/Qwen3-8B-GGUF", "Qwen3-8B-Q4_K_M.gguf"),
    "qwen3:14b": ("Qwen/Qwen3-14B-GGUF", "Qwen3-14B-Q4_K_M.gguf"),
    "qwen3:32b": ("Qwen/Qwen3-32B-GGUF", "Qwen3-32B-Q4_K_M.gguf"),
    "gpt-oss:20b": ("ggml-org/gpt-oss-20b-GGUF", "gpt-oss-20b-MXFP4.gguf"),
    "gpt-oss:120b": ("ggml-org/gpt-oss-120b-GGUF", "gpt-oss-120b-MXFP4.gguf"),
    "devstral:24b": ("mistralai/Devstral-Small-2507_gguf", "Devstral-Small-2507-Q4_K_M.gguf"),
    "mistral-small3.2:24b": ("unsloth/Mistral-Small-3.2-24B-Instruct-2506-GGUF", "Mistral-Small-3.2-24B-Instruct-2506-Q4_K_M.gguf"),
    "llama3.2:3b": ("bartowski/Llama-3.2-3B-Instruct-GGUF", "Llama-3.2-3B-Instruct-Q4_K_M.gguf"),
    "llama3.1:8b": ("bartowski/Meta-Llama-3.1-8B-Instruct-GGUF", "Meta-Llama-3.1-8B-Instruct-Q4_K_M.gguf"),
    "llama3.3:70b": ("bartowski/Llama-3.3-70B-Instruct-GGUF", "Llama-3.3-70B-Instruct-Q4_K_M.gguf"),
    "gemma3:1b": ("ggml-org/gemma-3-1b-it-GGUF", "gemma-3-1b-it-Q4_K_M.gguf"),
    "gemma3:4b": ("ggml-org/gemma-3-4b-it-GGUF", "gemma-3-4b-it-Q4_K_M.gguf"),
    "gemma3:12b": ("ggml-org/gemma-3-12b-it-GGUF", "gemma-3-12b-it-Q4_K_M.gguf"),
    "gemma3:27b": ("ggml-org/gemma-3-27b-it-GGUF", "gemma-3-27b-it-Q4_K_M.gguf"),
    "deepseek-r1:8b": ("unsloth/DeepSeek-R1-0528-Qwen3-8B-GGUF", "DeepSeek-R1-0528-Qwen3-8B-Q4_K_M.gguf"),
    "deepseek-r1:14b": ("bartowski/DeepSeek-R1-Distill-Qwen-14B-GGUF", "DeepSeek-R1-Distill-Qwen-14B-Q4_K_M.gguf"),
    "deepseek-r1:32b": ("bartowski/DeepSeek-R1-Distill-Qwen-32B-GGUF", "DeepSeek-R1-Distill-Qwen-32B-Q4_K_M.gguf"),
    "phi4-mini:3.8b": ("unsloth/Phi-4-mini-instruct-GGUF", "Phi-4-mini-instruct-Q4_K_M.gguf"),
    "phi4:14b": ("unsloth/phi-4-GGUF", "phi-4-Q4_K_M.gguf"),
}


def get(url):
    return json.loads(subprocess.run(["curl", "-sfL", "-m", "30", url], check=True, capture_output=True).stdout)


def lookup(repo, file):
    info = get(f"https://huggingface.co/api/models/{repo}")
    if info.get("gated"):
        raise SystemExit(f"{repo} is gated: pick a repository anyone can download from")
    for entry in get(f"https://huggingface.co/api/models/{repo}/tree/main"):
        if entry["path"] == file:
            lfs = entry.get("lfs") or {}
            return entry["size"], lfs.get("oid") or lfs.get("sha256")
    raise SystemExit(f"{repo} has no {file}")


def main():
    seen = set()
    for path in sorted(OFFICIAL.glob("model-*/extension.json")):
        manifest = json.loads(path.read_text())
        for model in manifest["contributes"]["localModels"]:
            source = SOURCES.get(model["id"])
            if not source:
                raise SystemExit(f"{model['id']} has no source in SOURCES")
            size, sha256 = lookup(*source)
            if not sha256:
                raise SystemExit(f"{source} has no SHA-256")
            model["size"] = size
            model["huggingFace"] = {"repo": source[0], "file": source[1], "sha256": sha256}
            seen.add(model["id"])
            print(f"{model['id']:24} {size / 1e9:6.2f} GB  {source[0]}/{source[1]}")
        path.write_text(json.dumps(manifest, indent=2) + "\n")
    missing = set(SOURCES) - seen
    if missing:
        raise SystemExit(f"no manifest lists {sorted(missing)}")


if __name__ == "__main__":
    main()
