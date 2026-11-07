"""One focused actual-shell dispatch/custody check, with private fake Linux inputs.

No Linux applet, real mount, native service, process signaling, /run or userdata access.
"""
import json
import os
from pathlib import Path
import shlex
import subprocess
import sys
import tempfile
import unittest

HERE = Path(__file__).absolute().parent
STUB = r'''
import json,os,pathlib,shutil,stat,sys
r=pathlib.Path(__ROOT__); args=sys.argv[1:]; proc=r/'proc'; daemon=str(r/'native')
def log(value):
 with (r/'calls').open('a') as f:f.write(json.dumps(value)+'\n')
if pathlib.Path(sys.argv[0]).name=='ssd':
 log(args)
 pidfile=pathlib.Path(args[args.index('-p')+1]) if '-p' in args else None
 if '-t' in args:sys.exit(0 if (proc/'48001').exists() else 1)
 if '-S' in args:
  assert os.environ['DISC_SPOTIFY_ART']=='1' and os.environ['DISC_SPOTIFY_QUEUE']=='1'
  assert 'DISC_PLAYBACK_DIAGNOSTIC' not in os.environ
  print('public startup event',flush=True)
  assert args==['-S','-m','-u',str(os.geteuid()),'-x',daemon,'-p',str(r/'run/native.pid'),'--','--resident-service','--scratch-dir',str(r/'run/scratch'),'--manage-audio-helper','--audio-helper','/opt/diskos/bin/disc-audio']
  p=proc/'48001';p.mkdir();(p/'exe').symlink_to(r/'native')
  (p/'stat').write_text('48001 (disc-resident-s) '+' '.join(['S']+['0']*18+['12345']+['0']*5)+'\n')
  (p/'cmdline').write_bytes(daemon.encode()+b'\0--resident-service\0--scratch-dir\0'+str(r/'run/scratch').encode()+b'\0--manage-audio-helper\0--audio-helper\0/opt/diskos/bin/disc-audio\0')
  pidfile.write_text('48001\n');pidfile.chmod(0o600)
  import time
  while p.exists():time.sleep(0.01)
  sys.exit(0)
 assert args==['-K','-s',args[2],'-u',str(os.geteuid()),'-x',daemon,'-p',str(r/'run/native.pid')]
 assert args[2] in ('TERM','KILL')
 assert (r/'run/control.lock').is_dir()
 if args[2]=='KILL':
  assert (r/'run/native.stop').exists()
  assert (r/'run/native.owner').read_text().strip()=='48001 12345 '+str(os.stat(proc/'48001/exe').st_ino)
 p=proc/pidfile.read_text().strip()
 if not p.exists():sys.exit(1)
 if os.readlink(p/'exe')!=daemon:sys.exit(1)
 if not (r/'hold').exists() or args[2]=='KILL':shutil.rmtree(p)
 sys.exit(0)
name=args.pop(0)
if name=='id':print(os.geteuid())
elif name=='cat':sys.stdout.buffer.write(pathlib.Path(args[0]).read_bytes())
elif name=='readlink':print(os.readlink(args[0]))
elif name=='tr':sys.stdout.buffer.write(sys.stdin.buffer.read().replace(b'\0',b'\n'))
elif name=='sleep':
 # The hook's waits are poll budgets measured against real process start-up; each stub call here is itself a Python
 # start-up. Keep every sleep a fixed fraction of the requested seconds so those budgets keep their proportions.
 import time;time.sleep(float(args[0])*0.3)
elif name=='mount':
 log(['mount']+args)
 assert args==['-t','mqueue','-o','nosuid,nodev,noexec','mqueue',str(r/'queues')]
 if (r/'mount-fail').exists():sys.exit(1)
 fs='tmpfs' if (r/'mount-wrong').exists() else 'mqueue'
 (proc/'mounts').write_text(f'tmpfs {r/"ram"} tmpfs rw 0 0\nmqueue {r/"queues"} {fs} rw,nosuid,nodev,noexec 0 0\n')
 if (r/'mount-queues').exists():
  for n in ('ui','player'):(r/'queues'/n).touch()
elif name=='mv':
 assert args==[str(r/'run/native.log'),str(r/'run/native.log.1')]
 assert (r/'run/control.lock').is_dir() and not (proc/'48001').exists()
 pathlib.Path(args[0]).replace(args[1])
elif name=='mkfifo':
 assert args[:2]==['-m','600'];os.mkfifo(args[2],0o600)
elif name=='rm':
 for n in args:
  p=pathlib.Path(n);assert p.parent==r/'run' and p.name in {'native.pid','native.owner','native.output','native.watch','native.stop'};p.unlink()
elif name=='ls':
 flag,n=args;s=os.stat(n) if 'L' in flag else os.lstat(n)
 if flag=='-diL': print(f'{s.st_ino} {n}')
 else:
  assert flag=='-ldn'
  extra=' extra' if (r/'malformed-ls').exists() else ''
  print(f'{stat.filemode(s.st_mode)} {s.st_nlink} {s.st_uid} {s.st_gid} {s.st_size} Jan 1 00:00 {n}{extra}')
else:raise AssertionError(name)
'''


class InitHook(unittest.TestCase):
    def test_actual_hook_dispatch_readiness_identity_and_normal_stop(self):
        with tempfile.TemporaryDirectory(prefix='disc-init-hook-') as temporary:
            root = Path(temporary).resolve()
            for name in ('proc', 'queues', 'userdata'):
                (root/name).mkdir(mode=0o700)
            mounts = root/'proc/mounts'
            runtime_mount = f'tmpfs {root/"ram"} tmpfs rw 0 0\n'
            correct_mount = runtime_mount + f'mqueue {root/"queues"} mqueue rw,nosuid,nodev,noexec 0 0\n'
            (root/'proc/uptime').write_text('100.00 0.00\n')
            mounts.write_text(correct_mount)
            native = root/'native'; native.write_text('not executable code\n'); native.chmod(0o500)
            ready = root/'ready'; ready.touch()
            selected = root/'selected'; selected.write_text('#!/bin/sh\nexit 0\n'); selected.chmod(0o500)
            for name in ('ssd', 'bb'):
                path = root/name
                path.write_text('#!'+sys.executable+'\n'+STUB.replace('__ROOT__', repr(str(root))))
                path.chmod(0o500)
            source = (HERE.parent/'init/S99disc_spotify').read_text()
            replacements = {
                'DAEMON=/opt/diskos/bin/disc-resident-service': 'DAEMON='+shlex.quote(str(native)),
                'SSD=/sbin/start-stop-daemon': 'SSD='+shlex.quote(str(root/'ssd')),
                'BB=/bin/busybox': 'BB='+shlex.quote(str(root/'bb')),
                'SELECTED=/opt/diskos/bin/diskos-selected': 'SELECTED='+shlex.quote(str(selected)),
                'READY=/tmp/.diskos_ready': 'READY='+shlex.quote(str(ready)),
                'DATA=/usr/data/disc-spotify': 'DATA='+shlex.quote(str(root/'userdata/disc-spotify')),
                'RUN_MOUNT=/run': 'RUN_MOUNT='+shlex.quote(str(root/'ram')),
                'RUN=/run/disc-spotify': 'RUN='+shlex.quote(str(root/'run')),
                'PROC=/proc': 'PROC='+shlex.quote(str(root/'proc')),
                'QUEUES=/dev/mqueue': 'QUEUES='+shlex.quote(str(root/'queues')),
                'ROOT_UID=0': 'ROOT_UID='+str(os.geteuid()),
                '[ ! -L /usr/data ] && [ -d /usr/data ]':
                    '[ ! -L '+shlex.quote(str(root/'userdata'))+' ] && [ -d '+shlex.quote(str(root/'userdata'))+' ]',
            }
            for old, new in replacements.items():
                self.assertEqual(source.count(old), 1)
                source = source.replace(old, new)
            # The macOS fixture has synthetic procfs only for the native. Watcher
            # liveness uses its real host PID; native custody checks stay intact.
            start = source.index('watch_alive() {')
            end = source.index('queue_exists() {', start)
            source = source[:start] + 'watch_alive() { private_file "$WATCH" && read -r PID watch_start < "$WATCH" && kill -0 "$PID" 2>/dev/null; }\n' + source[end:]
            source = source.replace('if process_start; then\n    (set -C;', 'if STARTTIME=54321; then\n    (set -C;')
            hook = root/'S99disc_spotify'; hook.write_text(source);hook.chmod(0o500)
            def call(action, status, marker, wait_stop=True):
                result = subprocess.run(['/bin/sh', str(hook), action], stdin=subprocess.DEVNULL,
                    stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=20, check=False)
                self.assertEqual(result.returncode,status,result.stdout+result.stderr)
                self.assertIn(marker.encode(),result.stdout+result.stderr)
                if action == 'restart' and status == 0:
                    self.assertEqual(result.stdout,b'disc_spotify: RESTARTED_OWNED_ONLY\n')
                    self.assertEqual(result.stderr,b'')
                    self.assertTrue((root/'run/native.owner').exists())
                if action == 'stop' and status == 0 and wait_stop:
                    import time
                    time.sleep(0.1)
            def calls():
                return [json.loads(s) for s in (root/'calls').read_text().splitlines()] if (root/'calls').exists() else []
            def mount_calls():
                return [c for c in calls() if c[0]=='mount']
            call('capabilities',0,'restart'); self.assertFalse((root/'run').exists())
            call('invalid',2,'USAGE_START_STOP_OR_RESTART'); self.assertFalse((root/'run').exists())
            call('stop',0,'ALREADY_STOPPED'); self.assertFalse((root/'run').exists())
            ready.unlink(); call('start',0,'DISABLED');self.assertFalse((root/'run').exists());ready.touch()
            (root/'malformed-ls').touch();call('start',1,'RUNTIME_REFUSED');(root/'malformed-ls').unlink()
            call('start',1,'STOCK_QUEUES_PENDING');self.assertFalse(any('-S' in c for c in calls()))
            self.assertEqual(mount_calls(),[])  # An existing mqueue view is never remounted.
            for name in ('ui','player'):(root/'queues'/name).touch()
            call('start',0,'STARTED_OWNED_ONLY')
            self.assertEqual((root/'run').stat().st_mode&0o777,0o700)
            self.assertIn('public startup event', (root/'run/native.log').read_text())
            self.assertFalse((root/'run/native.output').exists())
            self.assertEqual((root/'run/native.owner').stat().st_mode&0o777,0o600)
            owner=(root/'run/native.owner').read_bytes()
            call('start',0,'ALREADY_RUNNING');self.assertEqual(sum('-S' in c for c in calls()),1)
            # A second link invalidates private-record admission; no signal.
            alias=root/'pid-alias';os.link(root/'run/native.pid',alias)
            before=len(calls());call('stop',1,'OWNER_REFUSED');self.assertEqual(len(calls()),before);alias.unlink()
            # Same PID/exe/argv but changed starttime is foreign; never signal it.
            statfile=root/'proc/48001/stat'; original=statfile.read_text();statfile.write_text(original.replace('12345','98765'))
            before=len(calls());call('stop',1,'OWNER_REFUSED');self.assertEqual(len(calls()),before)
            self.assertEqual((root/'run/native.owner').read_bytes(),owner);statfile.write_text(original)
            (root/'hold').touch();call('stop',1,'STOP_PENDING')
            self.assertTrue((root/'run/native.owner').exists());self.assertTrue((root/'proc/48001').exists())
            self.assertFalse(any('KILL' in c or '-9' in c for c in calls()));(root/'hold').unlink()
            # Restart alone escalates a held owner; marker must be cleared and
            # old evidence retained before new custody is acknowledged.
            (root/'hold').touch()
            (root/'run/native.log').write_text('before restart\n')
            call('restart',0,'RESTARTED_OWNED_ONLY')
            self.assertEqual((root/'run/native.log.1').read_text(),'before restart\n')
            self.assertFalse((root/'run/native.stop').exists())
            self.assertTrue(any('KILL' in c for c in calls()))
            (root/'hold').unlink()
            # Graceful restart rotates over the previous checked private backup.
            (root/'run/native.log').write_text('before graceful restart\n')
            before=sum('KILL' in c for c in calls())
            call('restart',0,'RESTARTED_OWNED_ONLY')
            self.assertEqual(sum('KILL' in c for c in calls()),before)
            self.assertEqual((root/'run/native.log.1').read_text(),'before graceful restart\n')
            call('stop',0,'STOP_OBSERVED_STATUS_UNKNOWN');self.assertFalse((root/'run/native.owner').exists())
            self.assertFalse((root/'run/native.pid').exists());call('stop',0,'ALREADY_STOPPED')
            self.assertFalse((root/'run/control.lock').exists())
            self.assertTrue((root/'userdata/disc-spotify/vault').is_dir())
            self.assertFalse((root/'userdata/disc-spotify/scratch').exists())
            self.assertEqual((root/'run/scratch').stat().st_mode&0o777,0o700)

            # A crash leaves the watcher in backoff. Stop then immediate Start
            # must wait for that old watcher, rather than report it as running.
            call('start',0,'STARTED_OWNED_ONLY')
            import shutil
            shutil.rmtree(root/'proc/48001')
            call('stop',0,'RETIRED_STATUS_UNKNOWN',wait_stop=False)
            call('start',0,'STARTED_OWNED_ONLY')
            call('stop',0,'STOP_OBSERVED_STATUS_UNKNOWN')

            mounts.write_text(correct_mount.replace(runtime_mount, ''))
            call('start',1,'RUNTIME_TMPFS_REQUIRED')
            mounts.write_text(correct_mount)
            legacy = root/'userdata/disc-spotify/scratch'
            legacy.mkdir(mode=0o700)
            call('start',0,'STARTED_OWNED_ONLY')
            self.assertFalse(legacy.exists())
            call('stop',0,'STOP_OBSERVED_STATUS_UNKNOWN')
            legacy.mkdir(mode=0o700); (legacy/'keep').write_text('keep')
            call('start',0,'STARTED_OWNED_ONLY')
            self.assertEqual((legacy/'keep').read_text(),'keep')
            call('stop',0,'STOP_OBSERVED_STATUS_UNKNOWN')

            # Absent view: mount exposes the existing stock queues, then startup proceeds.
            for name in ('ui','player'):(root/'queues'/name).unlink()
            (root/'queues').rmdir();mounts.write_text(runtime_mount);(root/'mount-queues').touch()
            call('start',0,'STARTED_OWNED_ONLY');self.assertEqual(len(mount_calls()),1)
            self.assertEqual(mounts.read_text(),correct_mount)
            call('stop',0,'STOP_OBSERVED_STATUS_UNKNOWN')
            self.assertEqual(mounts.read_text(),correct_mount)
            self.assertTrue((root/'queues/ui').exists());self.assertTrue((root/'queues/player').exists())
            call('start',0,'STARTED_OWNED_ONLY');self.assertEqual(len(mount_calls()),1)
            call('stop',0,'STOP_OBSERVED_STATUS_UNKNOWN')

            # Refuse a different filesystem, ambiguous mounts, redirected view or non-directory.
            before=len(mount_calls());starts=sum('-S' in c for c in calls())
            mounts.write_text(correct_mount.replace(' mqueue rw', ' tmpfs rw'))
            call('start',1,'MQUEUE_VIEW_REFUSED')
            mounts.write_text(correct_mount*2);call('start',1,'MQUEUE_VIEW_REFUSED')
            mounts.write_text(correct_mount)
            (root/'queues').rename(root/'saved-queues');(root/'queues').symlink_to(root/'saved-queues')
            call('start',1,'MQUEUE_VIEW_REFUSED');(root/'queues').unlink()
            (root/'queues').touch();call('start',1,'MQUEUE_VIEW_REFUSED');(root/'queues').unlink()
            (root/'saved-queues').rename(root/'queues')
            self.assertEqual(len(mount_calls()),before);self.assertEqual(sum('-S' in c for c in calls()),starts)

            # A failed mount, or a successful command with the wrong resulting filesystem, cannot launch.
            for name in ('ui','player'):(root/'queues'/name).unlink()
            mounts.write_text(runtime_mount);(root/'mount-fail').touch()
            call('start',1,'MQUEUE_VIEW_REFUSED');self.assertEqual(len(mount_calls()),before+1)
            self.assertEqual(mounts.read_text(),runtime_mount);(root/'mount-fail').unlink()
            (root/'mount-wrong').touch();call('start',1,'MQUEUE_VIEW_REFUSED')
            self.assertEqual(len(mount_calls()),before+2);self.assertEqual(sum('-S' in c for c in calls()),starts)


if __name__=='__main__':unittest.main()
