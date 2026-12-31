use super::*;
use std::io::Write;

fn fixture() -> std::path::PathBuf {
    static ID: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "procwatch-reader-{}-{}",
        std::process::id(),
        ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir.join("out.log")
}

fn append(path: &Path, bytes: &[u8]) {
    std::fs::OpenOptions::new()
        .append(true)
        .open(path)
        .unwrap()
        .write_all(bytes)
        .unwrap();
}

#[tokio::test]
async fn sparse_large_file_tail_and_incremental_follow() {
    let path = fixture();
    let mut file = std::fs::File::create(&path).unwrap();
    file.set_len(1024 * 1024 * 1024).unwrap();
    file.seek(SeekFrom::End(0)).unwrap();
    file.write_all(b"\none\r\ntwo\n").unwrap();
    let (mut follow, lines) = LogFollower::with_tail(&path, 2).await.unwrap();
    assert_eq!(lines, ["one", "two"]);
    assert!(tail_file(&path, 0).await.unwrap().is_empty());
    append(&path, b"three\n");
    assert_eq!(follow.read_lines(&path).await.unwrap(), ["three"]);
    assert!(follow.read_lines(&path).await.unwrap().is_empty());
    drop(follow);
    drop(file);
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[tokio::test]
async fn follows_split_utf8_rotation_and_copytruncate() {
    let path = fixture();
    std::fs::write(&path, b"prefix\n").unwrap();
    let (mut follow, _) = LogFollower::with_tail(&path, 1).await.unwrap();
    append(&path, &[0xe4, 0xbd]);
    assert!(follow.read_lines(&path).await.unwrap().is_empty());
    append(&path, &[0xa0, b'\n']);
    assert_eq!(follow.read_lines(&path).await.unwrap(), ["你"]);
    append(&path, b"old-final\n");
    std::fs::rename(&path, path.with_extension("old")).unwrap();
    std::fs::write(&path, b"prefix\nnew\n").unwrap();
    assert_eq!(
        follow.read_lines(&path).await.unwrap(),
        ["old-final", "prefix", "new"]
    );
    std::fs::write(&path, b"prefix\nregrown-longer\n").unwrap();
    assert_eq!(
        follow.read_lines(&path).await.unwrap(),
        ["prefix", "regrown-longer"]
    );
    std::fs::write(&path, b"x\n").unwrap();
    assert_eq!(follow.read_lines(&path).await.unwrap(), ["x"]);
    drop(follow);
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[tokio::test]
async fn follows_long_lines_with_bounded_pending_buffer() {
    let path = fixture();
    std::fs::write(&path, []).unwrap();
    let (mut follower, _) = LogFollower::with_tail(&path, 0).await.unwrap();
    append(&path, &vec![b'x'; FOLLOW_LIMIT * 3]);
    let mut bytes = 0;
    for _ in 0..3 {
        bytes += follower
            .read_lines(&path)
            .await
            .unwrap()
            .iter()
            .map(String::len)
            .sum::<usize>();
        assert!(follower.pending.len() < FOLLOW_LIMIT);
    }
    assert_eq!(bytes, FOLLOW_LIMIT * 3);
    drop(follower);
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}
