// scripts/test-native.sh bounds this disposable container to 64 tasks.
// Never try to exhaust threads on an unrestricted development host.
pub struct Occupied(Vec<(std::sync::mpsc::Sender<()>, std::thread::JoinHandle<()>)>);

impl Occupied {
    pub fn fill() -> Self {
        assert_eq!(std::env::var("DISC_TEST_THREAD_LIMIT").as_deref(), Ok("1"));
        let mut slots = Self(Vec::new());
        for _ in 0..=64 {
            let (tx, rx) = std::sync::mpsc::channel();
            match std::thread::Builder::new().stack_size(128 * 1024).spawn(move || {
                let _ = rx.recv();
            }) {
                Ok(handle) => slots.0.push((tx, handle)),
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => return slots,
                Err(error) => panic!("unexpected thread error: {error}"),
            }
        }
        panic!("missing container PID limit");
    }
    pub fn free_one(&mut self) {
        let (tx, handle) = self.0.pop().unwrap();
        drop(tx);
        handle.join().unwrap();
    }
}
impl Drop for Occupied {
    fn drop(&mut self) {
        while !self.0.is_empty() { self.free_one(); }
    }
}
