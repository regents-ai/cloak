"""Encrypted guest payment-disk and payer crash-recovery checks."""
import hashlib, json, re, secrets, shutil
from pathlib import Path
import pytest
from guest_boot import (ADDRESS, DEPLOYMENT, NOTE, PAY_HOME, PAY_LOG, Disk, fake_tor, pay, pay_files, pay_marker, routes,
                        run, sandbox, write_pay_files)

MARKER = pay_marker()
FILES = pay_files(MARKER)
READ = pay("read", f"grep ' {PAY_HOME} ' /proc/mounts; for file in {ADDRESS} {NOTE}; do cat $file; echo; done")
PAYER = pay("payer", f"cat {PAY_LOG}; find .config | xargs stat -c '%i %n'")
OPEN, READY, STOP = "cloak-guest: payment disk open", "cloak-guest: payer ready", "cloak-guest: payment disk did not open: "
digest = lambda path: hashlib.sha256(path.read_bytes()).hexdigest()

def result(console: str, name: str) -> dict | None:
    prefix = '{"name":' + json.dumps(name)
    for line in console.splitlines(keepends=True):
        if line.startswith(prefix) and line.endswith("\n"): return json.loads(line)
    return None

def payer(console: str) -> tuple[list[str], dict[str, str]]:
    log, inodes = [], {}
    for line in result(console, "payer")["output"].splitlines():
        if re.fullmatch(r"\d+ \.config\S*", line):
            inode, path = line.split(); inodes[path] = inode
        else:
            log.append(re.sub(r"^cloak-pay \d{4}/\d\d/\d\d \d\d:\d\d:\d\d ", "", line))
    return log, inodes

def boot(folder: Path, cases: list[dict], disk: Disk | None) -> str:
    console, err, rc = run(folder, cases, fake_tor(folder, "ready"), disk=disk)
    assert rc == 0, err
    return console

def refused(folder: Path, disk: Disk) -> tuple[str, str, str]:
    before = digest(disk.image)
    return boot(folder, [READ], disk), before, digest(disk.image)

@pytest.fixture(scope="module")
def boots(tmp_path_factory) -> dict:
    f = {n: tmp_path_factory.mktemp(n) for n in ("first", "second", "wrong", "damaged", "again", "none")}
    disk = Disk.blank(f["first"])
    first, _, _ = run(f["first"], [PAYER, write_pay_files("write", FILES), pay("hold", "sleep 600")],
                      fake_tor(f["first"], "ready"), disk=disk, until=lambda c: result(c, "write") is not None)
    disk.new = False
    second = boot(f["second"], [READ, PAYER], disk)
    seen = routes(f["first"]) + routes(f["second"])
    wrong_key = f["wrong"] / "wrong.key"; wrong_key.write_bytes(secrets.token_bytes(32))
    wrong = refused(f["wrong"], Disk(disk.image, wrong_key, False))
    damaged_image = f["damaged"] / "pay-disk.img"; shutil.copyfile(disk.image, damaged_image)
    with damaged_image.open("r+b") as img: img.write(secrets.token_bytes(32 << 10))
    damaged = refused(f["damaged"], Disk(damaged_image, disk.key, False))
    again = refused(f["again"], Disk(disk.image, disk.key, True))
    none = boot(f["none"], [sandbox("nothing", "true")], None)
    return {"first": first, "second": second, "seen": seen, "wrong": wrong, "damaged": damaged, "again": again, "none": none, "image": disk.image}

def test_a_disk_cut_off_after_its_files_were_written_opens_with_each_file_as_written(boots):
    first, second = boots["first"], boots["second"]
    assert OPEN in first and result(first, "write")["exit"] == 0, first
    assert result(first, "hold") is None and "agent check exited" not in first, first
    assert OPEN in second and result(second, "read")["exit"] == 0, second
    mount, *files = result(second, "read")["output"].splitlines()
    device, point, kind, options = mount.split()[:4]
    assert (device, point, kind) == ("/dev/mapper/cloak-pay", PAY_HOME, "ext4") and {"sync", "nosuid", "nodev", "noexec"} <= set(options.split(",")), mount
    assert files == list(FILES.values())

def test_the_payer_starts_on_a_new_disk_and_again_on_the_state_it_left(boots):
    first, second = boots["first"], boots["second"]
    assert READY in first and READY in second, first + second
    (first_log, made), (second_log, found) = payer(first), payer(second)
    assert first_log == ["wallet: no note"] and second_log == ["wallet: a note"]
    assert DEPLOYMENT in made and {p: found.get(p) for p in made} == made and set(found) - set(made) == {ADDRESS, NOTE}
    assert boots["seen"] == []

def test_a_boot_with_no_disk_starts_no_payer(boots):
    c = boots["none"]
    assert result(c, "nothing")["exit"] == 0 and "cloak-guest: agent check exited 0" in c
    assert OPEN not in c and "cloak-guest: payer" not in c

@pytest.mark.parametrize("boot_name, reason", [
    ("wrong", "No key available with this passphrase."),
    ("damaged", "Device /dev/vda is not a valid LUKS device."),
    ("again", "the new image is not blank"),
])
def test_a_disk_that_does_not_open_ends_the_guest_and_is_left_as_it_was(boots, boot_name, reason):
    c, before, after = boots[boot_name]
    assert STOP + reason in c and OPEN not in c and result(c, "read") is None and before == after

def test_the_image_holds_none_of_what_was_written_inside_it(boots):
    assert MARKER in result(boots["second"], "read")["output"]
    assert MARKER.encode() not in boots["image"].read_bytes()
