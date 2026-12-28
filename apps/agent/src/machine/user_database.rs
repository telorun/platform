//! **The user database of an instance** on a machine whose instances have a root of their own: the
//! `/etc/passwd` and `/etc/group` it is given to read, so that the number it runs as has a name. No Node twin.

use std::io;
use std::path::Path;

use super::instances::Mount;

/// The name of the user an instance runs as, and of its group.
const USER: &str = "telo";
/// The home an instance has: its own writable `/tmp`.
const HOME: &str = "/tmp";

fn passwd(uid: u32) -> String {
    format!(
        "root:x:0:0:root:/root:/usr/sbin/nologin\n\
         nobody:x:65534:65534:nobody:/nonexistent:/usr/sbin/nologin\n\
         {USER}:x:{uid}:{uid}:{USER}:{HOME}:/bin/sh\n"
    )
}

fn group(gid: u32) -> String {
    format!("root:x:0:\nnobody:x:65534:\n{USER}:x:{gid}:\n")
}

/// Writes both for an instance that runs as `uid`, and the gid of the same number, into `directory`; what
/// mounts them.
pub fn write(directory: &Path, uid: u32) -> io::Result<[Mount; 2]> {
    let file = |name: &str, text: String| {
        let from = directory.join(name);
        std::fs::write(&from, text)?;
        // Whatever this program's mask, the instance reads it.
        crate::platform::set_mode(&from, 0o644)?;
        Ok::<_, io::Error>(Mount { from, at: format!("/etc/{name}"), writable: false })
    };
    Ok([file("passwd", passwd(uid))?, file("group", group(uid))?])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn root_nobody_and_the_instance_s_own_number_as_telo_are_all_there_is() {
        assert_eq!(
            passwd(1_879_048_200),
            "root:x:0:0:root:/root:/usr/sbin/nologin\n\
             nobody:x:65534:65534:nobody:/nonexistent:/usr/sbin/nologin\n\
             telo:x:1879048200:1879048200:telo:/tmp:/bin/sh\n"
        );
        assert_eq!(group(1_879_048_200), "root:x:0:\nnobody:x:65534:\ntelo:x:1879048200:\n");
    }
}
