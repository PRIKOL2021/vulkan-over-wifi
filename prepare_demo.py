"""Copy only the benchmark recording out of the user's own OpenArena 0.8.8 data."""
import argparse
from hashlib import sha256
from pathlib import Path
import zipfile

DEMO = "demos/demo088-test1.dm_71"
SIZE = 1072309
SHA = "a939cef30d41e78d552785cfd6f0f9f6a42defe05fdfbf6dd84bd943b49c718b"


def checked(path):
    if path.is_symlink() or not path.is_file() or path.stat().st_size != SIZE:
        return False
    return sha256(path.read_bytes()).hexdigest() == SHA


def prepare(folder):
    root = Path(folder).resolve(strict=True)
    data = root/"baseoa"
    dest = data/DEMO
    if data.is_symlink() or dest.parent.is_symlink() or not data.is_dir():
        raise ValueError("Expected a baseoa directory inside the game folder")
    if dest.exists() or dest.is_symlink():
        if not checked(dest):
            raise ValueError("Existing demo differs. It has been left untouched.")
        return "Already present, SHA-256 verified"
    with zipfile.ZipFile(data/"pak6-patch088.pk3") as archive:
        info = archive.getinfo(DEMO)
        if info.file_size != SIZE:
            raise ValueError("Unexpected OpenArena demo size")
        raw = archive.read(info)
        if sha256(raw).hexdigest() != SHA:
            raise ValueError("Unexpected OpenArena demo data")
    dest.parent.mkdir(exist_ok=True)
    with dest.open("xb") as file:
        file.write(raw)
    if not checked(dest):
        raise ValueError("Unable to verify extracted demo")
    return "Standard OpenArena demo ready, SHA-256 verified"


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("game_folder", type=Path, help="directory containing baseoa/")
    try:
        print(prepare(cli.parse_args().game_folder))
    except (ValueError, KeyError, OSError, zipfile.BadZipFile) as exc:
        cli.exit(1, f"Could not prepare the standard demo. {exc}\n")
