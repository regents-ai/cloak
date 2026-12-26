//! Extend only a verified, private copy of the published Linux image.
//! Entry names and owners match CloakHost.BootFiles and guest/image/boot.
use std::fs::File;
use std::io::{self, Seek, Write};

fn align(file: &mut File) -> io::Result<()> {
    let n = file.stream_position()?.next_multiple_of(4);
    file.set_len(n)?;
    file.seek(io::SeekFrom::Start(n))?;
    Ok(())
}

pub(super) fn append(
    file: &mut File,
    adapter: &[u8],
    rewriter: &[u8],
    disk: Option<(&[u8; 32], bool)>,
    cover: bool,
) -> io::Result<()> {
    file.seek(io::SeekFrom::End(0))?;
    align(file)?;
    let mut inode = 0u32;
    let mut add = |name: &str, mode: u32, uid: u32, gid: u32, data: &[u8]| {
        inode += 1;
        file.write_all(b"070701")?;
        let (ino, mode) = if name == "TRAILER!!!" {
            (0, 0)
        } else {
            (inode, mode | 0o100000)
        };
        let fields = [
            ino,
            mode,
            uid,
            gid,
            1,
            0,
            data.len() as u32,
            0,
            0,
            0,
            0,
            name.len() as u32 + 1,
            0,
        ];
        for field in fields {
            write!(file, "{field:08X}")?;
        }
        write!(file, "{name}\0")?;
        align(file)?;
        file.write_all(data)?;
        align(file)
    };
    add("run/cloak/adapter-token", 0o400, 1001, 1001, adapter)?;
    add("run/cloak/rewriter-key", 0o440, 0, 1003, rewriter)?;
    add("etc/cloak/cases.jsonl", 0o444, 0, 0, &[])?;
    add("etc/cloak/model", 0o444, 0, 0, b"cloak-local")?;
    add("etc/cloak/serve", 0o444, 0, 0, &[])?;
    if !cover {
        add("etc/cloak/cover.json", 0o444, 0, 0, br#"{"urls":[]}"#)?;
    }
    if let Some((key, new)) = disk {
        add("run/cloak/pay-disk-key", 0o400, 0, 0, key)?;
        if new {
            add("etc/cloak/pay-disk-new", 0o444, 0, 0, &[])?;
        }
    }
    add("TRAILER!!!", 0, 0, 0, &[])
}
