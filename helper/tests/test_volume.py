# Adapted from receiver-volume/test_volume.py: retain behavioral checks;
# historical builder/donor custody checks belong to the research archive.
"""Focused production-method fixture; no device, Docker or full RTSP handshake."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest
HERE = Path(__file__).resolve().parent.parent / 'src'

def source(path):
    for p in (path, *path.parents):
        if p.is_symlink():
            raise ValueError('source_symlink')
    with os.fdopen(os.open(path, os.O_RDONLY | os.O_NOFOLLOW), 'rb') as f:
        before = os.fstat(f.fileno())
        raw = f.read()
        after = os.fstat(f.fileno())
    if before != after or len(raw) != after.st_size:
        raise ValueError('source_changed')
    return raw.decode()

def part(text, begin, end):
    if text.count(begin) != 1:
        raise ValueError('marker')
    return begin + text.split(begin, 1)[1].split(end, 1)[0]

def harness():
    text = source(HERE / 'control.rs')
    return '\n'.join(['use std::fmt::{self, Write as FmtWrite}; use std::sync::atomic::{AtomicBool, Ordering}; use std::time::{Duration, Instant};', 'const REQUEST_CAP:usize=4096; const STEPS:usize=131072; const OPERATION:Duration=Duration::from_millis(750); const SLICE:Duration=Duration::from_millis(25);', '#[derive(Debug,Clone,Copy,PartialEq,Eq)]', part(text, 'pub(crate) enum Error {', 'impl Error {'), part(text, 'struct Buffer<const N:', 'fn base64('), part(text, 'struct Budget', 'fn transient('), '#[derive(Clone, Copy)]', part(text, 'enum Method {', 'struct SessionToken'), part(text, 'struct SessionToken', 'fn trim_ows('), 'struct ControlSession { cseq:u32,sid:u32,session:Option<SessionToken>,sent:Vec<Vec<u8>>,reply:Result<(),Error> }', 'impl ControlSession {', part(text, '    fn initial_volume(', '    fn request('), part(text, '    fn request(', '    fn exchange('), 'fn exchange(&mut self,method:Method,extra:&[u8],body:&[u8],budget:&mut Budget<\'_>)->Result<(),Error>{\n            budget.check()?;\n            assert!(method.session_bound());\n            assert_eq!(self.session.as_ref().unwrap().value().unwrap(),"1");\n            let request=self.request(method,extra,body)?;self.sent.push(request.bytes().to_vec());self.reply\n        } }', 'fn session(reply:Result<(),Error>)->ControlSession{let mut bytes=[0;127];bytes[0]=b\'1\';\n            ControlSession{cseq:4,sid:19,session:Some(SessionToken{bytes,len:1,timeout:None}),sent:vec![],reply}}\n        #[test] fn fixed_session_bound_request_and_ack(){\n            let flag=AtomicBool::new(false);let end=Instant::now()+Duration::from_secs(4);\n            let mut budget=Budget::until(end,&flag);let mut s=session(Ok(()));\n            assert_eq!(s.initial_volume(&mut budget),Ok(()));assert_eq!(s.cseq,5);assert_eq!(budget.end,end);\n            assert_eq!(s.sent.len(),1);let request=std::str::from_utf8(&s.sent[0]).unwrap();\n            assert!(request.starts_with("SET_PARAMETER rtsp://127.0.0.1/19 RTSP/1.0\\r\\nCSeq: 5\\r\\n"));\n            assert!(request.contains("Session: 1\\r\\nContent-Type: text/parameters\\r\\n"));\n            assert!(request.ends_with("Content-Length: 20\\r\\n\\r\\nvolume: -24.000000\\r\\n"));\n        }\n        #[test] fn rejected_missing_or_uncorrelated_ack_propagates_once(){\n            for error in [Error::Status,Error::Eof,Error::Framing,Error::Cseq,Error::Session,Error::Deadline]{\n                let flag=AtomicBool::new(false);let mut budget=Budget::new(&flag);let mut s=session(Err(error));\n                assert_eq!(s.initial_volume(&mut budget),Err(error));assert_eq!(s.sent.len(),1);assert_eq!(s.cseq,5);\n            }\n        }\n        #[test] fn expired_original_budget_does_not_send(){\n            let flag=AtomicBool::new(false);let end=Instant::now();let mut budget=Budget::until(end,&flag);let mut s=session(Ok(()));\n            assert_eq!(s.initial_volume(&mut budget),Err(Error::Deadline));assert!(s.sent.is_empty());assert_eq!(budget.end,end);\n        }\n        #[test] fn global_cancel_does_not_send(){\n            let flag=AtomicBool::new(false);let stop=AtomicBool::new(true);let mut budget=Budget::new(&flag);budget.stop=Some(&stop);let mut s=session(Ok(()));\n            assert_eq!(s.initial_volume(&mut budget),Err(Error::Cancelled));assert!(s.sent.is_empty());\n        }'])

class SourceTests(unittest.TestCase):

    def test_volume_ack_precedes_ready_and_data_admission(self):
        text = source(HERE / 'control.rs')
        start = text.index('this.exchange(Method::Record,')
        volume = text.index('this.initial_volume(&mut budget)?;', start)
        ready = text.index('this.state = State::PeerRecordAcknowledged;', volume)
        self.assertLess(start, volume)
        self.assertLess(volume, ready)
        self.assertIn('trace.phase = 8;', text[start:volume])
        self.assertIn('if let Err(e) = result { trace.error = startup_error_code(e); this.poison(); return Err(e); }', text)
        self.assertIn('self.state != State::PeerRecordAcknowledged || self.cseq != 5', source(HERE / 'bridge.rs'))
        self.assertIn('admitted(end,&CANCEL)?;session.sender_arm()?;', source(HERE / 'bridge.rs'))
if __name__ == '__main__':
    suite = unittest.defaultTestLoader.loadTestsFromTestCase(SourceTests)
    if not unittest.TextTestRunner(verbosity=2).run(suite).wasSuccessful():
        raise SystemExit(1)
    compiler = shutil.which('rustc')
    if not compiler:
        raise SystemExit('rustc is required for the volume fixture')
    with tempfile.TemporaryDirectory(prefix='disc-receiver-volume-') as directory:
        folder = Path(directory)
        src = folder / 'tests.rs'
        binary = folder / 'tests'
        src.write_text(harness())
        subprocess.run([compiler, '--edition=2021', '--test', '-Adead_code', str(src), '-o', str(binary)], check=True, timeout=30)
        subprocess.run([str(binary), '--test-threads=1'], check=True, timeout=10)
    # test-native.sh already invokes this helper test entrypoint. Keep the
    # production DACP socket/child fixtures in that gate without editing scripts/.
    subprocess.run(['cargo', 'test', '--offline', '--locked', '--test', 'dacp', '--',
                    '--test-threads=1'], cwd=HERE.parent, check=True, timeout=120)
