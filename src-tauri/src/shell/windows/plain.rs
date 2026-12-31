mod sandbox {
    use std::{io, path::Path};
    use windows::Win32::System::Threading::LPPROC_THREAD_ATTRIBUTE_LIST;

    pub(in crate::shell) enum Policy {}
    impl Policy {
        pub(super) fn check_program(&self, _: &Path) -> io::Result<()> { match *self {} }
    }
    pub(super) enum Environment {}
    impl Environment {
        pub(super) fn create(policy: &Policy) -> io::Result<Self> { match *policy {} }
        pub(super) fn attach(&self, _: LPPROC_THREAD_ATTRIBUTE_LIST) -> io::Result<()> { match *self {} }
    }
}

