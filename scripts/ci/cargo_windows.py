"""Save DirectML beside the compiler output without links to a previous Windows runner."""
import os
from pathlib import Path
import shutil


native = Path(os.environ["ORT_CACHE_DIR"]).resolve()
for dll in native.parent.rglob("DirectML.dll"):
    if dll.is_symlink():
        # Only copy from the build script's verified download inside this archive.
        source = dll.resolve(strict=True)
        source.relative_to(native)
        staged = dll.with_suffix(".tmp")
        shutil.copy2(source, staged)
        staged.replace(dll)
