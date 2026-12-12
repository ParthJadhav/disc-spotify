"""All USB and flash boundaries are mocked; no device is enumerated."""
import hashlib
import io
from pathlib import Path
import queue
import shutil
import subprocess
import sys
import tempfile
import threading
import types
import unittest
from unittest.mock import Mock, patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import guided_installer as gui
import package_release as package
import sign_macos


class Guided(unittest.TestCase):
    def backend(self):
        backend = Mock()
        backend.obtain.return_value = Path('/verified.zip')
        backend.count.return_value = 1
        backend.run.return_value = 0
        return backend

    def finish(self, controller):
        controller.worker.join(timeout=3)
        self.assertFalse(controller.worker.is_alive())

    def wait_event(self, controller, kind):
        while True:
            event, data = controller.events.get(timeout=3)
            if event == kind:
                return data

    def test_download_verify_then_wait_for_one_disc_then_install(self):
        backend = self.backend()
        backend.count.side_effect = [0, 1]
        controller = gui.Controller(backend)
        controller.start('install', download=True)
        self.finish(controller)
        backend.obtain.assert_called_once_with('install', None, True, controller.cancelled, controller.lock)
        self.assertEqual(backend.count.call_count, 2)
        self.assertEqual(backend.run.call_args.args[:2], ('install', Path('/verified.zip')))
        self.assertEqual(controller.state, 'done')

    def test_damaged_app_stops_install_before_firmware_and_usb_but_allows_restore(self):
        for command in ('install', 'restore-stock'):
            with self.subTest(command=command), \
                 patch.object(gui.cli, 'require_flash_host'), \
                 patch.object(gui.cli, 'check_portable_tools'), \
                 patch.object(gui.cli.recipe, 'component_manifest',
                              side_effect=ValueError('component bundle manifest mismatch')) as check, \
                 patch.object(gui.cli, 'obtain_firmware', return_value=Path('/verified.zip')) as obtain:
                controller = gui.Controller()
                controller.backend.count = Mock(return_value=1)
                controller.backend.run = Mock(return_value=0)
                controller.start(command, download=True)
                self.finish(controller)
                if command == 'install':
                    self.assertEqual(controller.state, 'failed')
                    check.assert_called_once_with(gui.cli.ROOT)
                    obtain.assert_not_called()
                    controller.backend.count.assert_not_called()
                    controller.backend.run.assert_not_called()
                else:
                    self.assertEqual(controller.state, 'done')
                    check.assert_not_called()
                    obtain.assert_called_once()
                    controller.backend.count.assert_called_once()
                    controller.backend.run.assert_called_once()

    def test_frozen_mac_reads_original_metadata_in_resources(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(sys, 'frozen', True, create=True), \
             patch.object(sys, 'platform', 'darwin'), patch.dict(gui.os.environ, {}, clear=True):
            contents = Path(tmp) / 'Contents'
            frameworks = contents / 'Frameworks'
            resources = contents / 'Resources/release'
            resources.mkdir(parents=True)
            (frameworks / 'release').mkdir(parents=True)
            pin = resources / 'component-manifest.json'
            pin.write_text('{"development_update_key": true}')
            (frameworks / 'release/component-manifest.json').symlink_to(pin)
            with patch.object(sys, '_MEIPASS', str(frameworks), create=True):
                self.assertEqual(gui.cli.release_root(), resources)
                gui._bundle_development_env()
                self.assertEqual(gui.os.environ.get('DISC_DEV_KEY'), '1')

    def test_unreadable_app_metadata_does_not_block_startup_for_restore(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(sys, 'frozen', True, create=True), \
             patch.object(sys, '_MEIPASS', tmp, create=True), patch.dict(gui.os.environ, {}, clear=True):
            release = Path(tmp) / 'release'
            release.mkdir()
            pin = release / 'component-manifest.json'
            for data in ('{', '[]', 'null', '[' * 2000 + ']' * 2000):
                pin.write_text(data)
                gui._bundle_development_env()
            other = release / 'other.json'
            other.write_text('{"development_ssh_at_boot": true}')
            pin.unlink()
            pin.symlink_to(other)
            gui._bundle_development_env()
            self.assertNotIn('DISC_DEV_SSH', gui.os.environ)
            self.assertNotIn('DISC_DEV_KEY', gui.os.environ)

    def test_stock_restore_starts_without_readable_app_version(self):
        # Import a fresh copy so module-level access to VERSION cannot go unnoticed.
        root = Path(__file__).resolve().parents[2]
        with tempfile.TemporaryDirectory() as tmp:
            stage = Path(tmp)
            shutil.copytree(root / 'firmware/image', stage / 'firmware/image')
            shutil.copytree(root / 'installer', stage / 'installer')
            version = stage / 'firmware/VERSION'
            for data in (None, b'\xff'):
                if data is not None:
                    version.write_bytes(data)
                with self.subTest(data=data):
                    result = subprocess.run([sys.executable, '-IB', '-c', """
import sys
from unittest.mock import patch
sys.path.insert(0, 'installer')
import guided_installer as guided
cli = guided.cli
with patch.object(cli, 'require_flash_host'), patch.object(cli, 'check_portable_tools'), \
     patch.object(cli, 'obtain_firmware', return_value='fixture'), patch.object(cli, 'run_diskos', return_value=0) as run:
    assert cli.main(['restore-stock', '--download']) == 0
    run.assert_called_once_with('restore-stock', 'fixture')
"""], cwd=stage, capture_output=True, text=True, timeout=15)
                    self.assertEqual(result.returncode, 0, result.stderr)

    def test_bad_zip_never_probes_usb_or_runs_backend(self):
        backend = self.backend()
        backend.obtain.side_effect = ValueError('zip SHA-256 mismatch')
        controller = gui.Controller(backend)
        controller.start('install', Path('/wrong.zip'))
        self.finish(controller)
        self.assertEqual(controller.state, 'failed')
        backend.count.assert_not_called()
        backend.run.assert_not_called()

    def test_multiple_devices_and_missing_backend_fail_closed(self):
        for count in (-1, 2):
            with self.subTest(count=count):
                backend = self.backend()
                backend.count.return_value = count
                controller = gui.Controller(backend)
                controller.start('install', download=True)
                self.finish(controller)
                self.assertEqual(controller.state, 'failed')
                backend.run.assert_not_called()

    def test_cancellation_during_download_does_not_probe_or_flash(self):
        backend = self.backend()
        entered, release = threading.Event(), threading.Event()
        def obtain(*args):
            entered.set()
            release.wait(3)
            return Path('/official.zip')
        backend.obtain.side_effect = obtain
        controller = gui.Controller(backend)
        controller.start('install', download=True)
        self.assertTrue(entered.wait(3))
        self.assertTrue(controller.cancel())
        self.assertEqual(controller.state, 'cancelling')
        release.set()
        self.finish(controller)
        self.assertEqual(controller.state, 'cancelled')
        backend.count.assert_not_called()
        backend.run.assert_not_called()

    def test_cancel_cache_repair_during_read_error_or_verification(self):
        data = b'synthetic zip'
        for when in ('read', 'timeout', 'verify'):
            with self.subTest(when=when), tempfile.TemporaryDirectory() as home:
                cache = Path(home) / '.disc-spotify/firmware'
                cache.mkdir(parents=True)
                target = cache / 'SNOWSKY_DISC_update_20260909_v257.zip'
                target.write_bytes(b'old')
                controller = gui.Controller()
                controller.backend.count = Mock(return_value=1)
                controller.backend.run = Mock(return_value=0)
                reads = []

                class Stream(io.BytesIO):
                    def read(self, size):
                        reads.append(size)
                        if when != 'verify':
                            controller.cancel()
                        if when == 'timeout':
                            raise TimeoutError
                        return super().read(size)

                    read1 = read

                verify = gui.cli.recipe.verify_firmware
                def check(path):
                    verify(path)
                    if when == 'verify':
                        controller.cancel()

                with patch.object(gui.cli, 'check_install_components'), \
                     patch.object(Path, 'home', return_value=Path(home)), \
                     patch('urllib.request.urlopen', return_value=Stream(data)), \
                     patch.object(gui.cli.recipe, 'FIRMWARE_SHA256', hashlib.sha256(data).hexdigest()), \
                     patch.object(gui.cli.recipe, 'verify_firmware', side_effect=check):
                    controller.start('install', download=True)
                    self.finish(controller)
                self.assertEqual(controller.state, 'cancelled')
                controller.backend.count.assert_not_called()
                controller.backend.run.assert_not_called()
                self.assertEqual(target.read_bytes(), b'old')
                self.assertEqual(list(cache.iterdir()), [target])
                self.assertEqual(len(reads), 2 if when == 'verify' else 1)

    def test_download_recovery_messages_and_rejection_before_usb(self):
        data = b'0123456789'
        for suffix in (b'789', b'bad'):
            with self.subTest(suffix=suffix), tempfile.TemporaryDirectory() as home:
                controller = gui.Controller()
                controller.backend.count = Mock(return_value=1)
                controller.backend.run = Mock(return_value=0)
                first = io.BytesIO(data[:7])
                first.length, first.status = 10, 200
                last = io.BytesIO(suffix)
                last.length, last.status = 3, 206
                last.getheader = Mock(return_value='bytes 7-9/10')
                with patch.object(gui.cli, 'require_flash_host'), patch.object(gui.cli, 'check_install_components'), \
                     patch.object(Path, 'home', return_value=Path(home)), \
                     patch('urllib.request.urlopen', side_effect=[first, last]), \
                     patch.object(gui.cli.recipe, 'FIRMWARE_SHA256', hashlib.sha256(data).hexdigest()):
                    controller.start('install', download=True)
                    self.finish(controller)
                messages = [d['message'] for k, d in controller.events.queue if k == 'status']
                self.assertIn('70%', messages[0])
                self.assertIn('Resuming', messages[1])
                self.assertIn('100%', messages[2])
                self.assertIn('checksum', messages[3])
                if suffix == b'bad':
                    self.assertEqual(controller.state, 'failed')
                    controller.backend.count.assert_not_called()
                    controller.backend.run.assert_not_called()
                else:
                    self.assertEqual(controller.state, 'done')
                    controller.backend.run.assert_called_once()

    def test_cancellation_while_waiting_and_duplicate_run(self):
        backend = self.backend()
        checked = threading.Event()
        backend.count.side_effect = lambda: (checked.set(), 0)[1]
        controller = gui.Controller(backend)
        controller.start('restore-stock', download=True)
        self.assertTrue(checked.wait(3))
        with self.assertRaisesRegex(ValueError, 'already active'):
            controller.start('install', download=True)
        self.assertTrue(controller.cancel())
        self.finish(controller)
        self.assertEqual(controller.state, 'cancelled')
        backend.run.assert_not_called()

    def test_confirmation_requires_fresh_real_answer_for_each_prompt(self):
        backend = self.backend()
        answers = []
        def run(command, firmware, events, confirm):
            answers.append(confirm('summary one'))
            answers.append(confirm('summary two'))
            return 3
        backend.run.side_effect = run
        controller = gui.Controller(backend)
        self.assertFalse(controller.resolve(True))
        controller.start('restore-stock', download=True)
        self.assertEqual(self.wait_event(controller, 'confirm')['summary'], 'summary one')
        self.assertTrue(controller.worker.is_alive())
        self.assertTrue(controller.resolve(True))
        self.assertEqual(self.wait_event(controller, 'confirm')['summary'], 'summary two')
        self.assertTrue(controller.worker.is_alive())
        self.assertFalse(controller.cancel())
        self.assertTrue(controller.resolve(False))
        self.finish(controller)
        self.assertEqual(answers, [True, False])
        self.assertEqual(controller.state, 'cancelled')

    def test_unknown_failure_never_says_done_or_retries(self):
        backend = self.backend()
        backend.run.side_effect = RuntimeError('UNKNOWN: leave powered for at least 25 minutes')
        controller = gui.Controller(backend)
        controller.start('install', download=True)
        self.finish(controller)
        self.assertEqual(controller.state, 'failed')
        backend.run.assert_called_once()
        events = list(controller.events.queue)
        self.assertIn('25 minutes', events[-1][1]['message'])

    def test_restore_success_and_nonzero_exit(self):
        for code, state in [(0, 'done'), (1, 'failed'), (3, 'cancelled')]:
            backend = self.backend()
            backend.run.return_value = code
            controller = gui.Controller(backend)
            controller.start('restore-stock', Path('/stock.zip'))
            self.finish(controller)
            self.assertEqual(controller.state, state)
            self.assertEqual(backend.run.call_args.args[0], 'restore-stock')

    def test_real_dispatch_preserves_build_and_write_errors(self):
        from diskos_installer import __main__ as upstream, errors, service
        for command, operation, problem in (
                ('install', 'do_install', errors.BuildError('full extraction failed', code='E232')),
                ('install', 'do_install', errors.FlashError('UNKNOWN', code='E301', action=errors.WAIT_THEN_RECOVER)),
                ('restore-stock', 'do_restore', errors.FlashError('UNKNOWN', code='E302', action=errors.WAIT_THEN_RECOVER))):
            writing = isinstance(problem, errors.FlashError)

            def fail(params, reporter, confirm):
                if writing and not confirm({'action': command}):
                    return {'aborted': True}
                raise problem

            original = gui.ui.err
            with (self.subTest(command=command, code=problem.code),
                  patch.object(upstream, '_Lock'),
                  patch.object(upstream.flasher, 'flash_eligible', return_value=True),
                  patch.object(gui.cli.recipe, 'component_manifest', return_value={}),
                  patch.object(service, operation, side_effect=fail) as run):
                controller = gui.Controller()
                controller.backend.obtain = Mock(return_value=Path('/verified.zip'))
                controller.backend.count = Mock(return_value=1)
                controller.start(command, download=True)
                if writing:
                    self.wait_event(controller, 'confirm')
                    self.assertTrue(controller.resolve(True))
                self.finish(controller)
                self.assertEqual(controller.state, 'failed')
                run.assert_called_once()
                events = list(controller.events.queue)
                message = events[-1][1]['message']
                self.assertIn(str(problem), message)
                self.assertIn(str(problem), ''.join(d['line'] for k, d in events if k == 'log'))
                self.assertEqual('Nothing was written' in message, not writing)
                self.assertIs(gui.ui.err, original)
                if not writing:
                    self.assertIn('Nothing was written', gui.failure_summary(message + ' ' * 180))

    def test_worker_start_failure_does_not_lock_the_window(self):
        controller = gui.Controller(self.backend())
        with patch.object(threading.Thread, 'start', side_effect=RuntimeError('no threads')):
            controller.start('install', download=True)
        self.assertEqual(controller.state, 'failed')
        controller.backend.obtain.assert_not_called()
        controller.start('install', download=True)
        self.finish(controller)
        self.assertEqual(controller.state, 'done')

    def test_long_recovery_message_stays_in_scrollable_details(self):
        from diskos_installer.errors import WAIT_THEN_RECOVER
        message = '[E301] UNKNOWN ' + 'line of diagnostic output\n' * 35 + WAIT_THEN_RECOVER
        app = gui.App.__new__(gui.App)
        app.controller = gui.Controller(self.backend())
        app.controller._state('failed', message)
        app.root, app.log = Mock(), Mock()
        app.started, app.inputs = None, []
        app.status, app.bar, app.cancel_button = Mock(), Mock(), Mock()
        tkinter = types.ModuleType('tkinter')
        tkinter.messagebox = Mock()
        with patch.dict(sys.modules, {'tkinter': tkinter}):
            app.poll()
        summary = app.status.configure.call_args.kwargs['text']
        self.assertIn('E301', summary)
        self.assertIn('details', summary)
        self.assertIn('at least 25 minutes', summary)
        self.assertLess(len(summary), 150)
        app.log.assert_called_once_with(message)

    def test_broken_confirmation_dialog_declines_and_keeps_polling(self):
        app = gui.App.__new__(gui.App)
        app.controller = Mock(state='confirm', events=queue.Queue())
        app.controller.events.put(('confirm', {'summary': 'fixture'}))
        app.root, app.log = Mock(), Mock()
        app.started, app.inputs, app.cancel_button = None, [], Mock()
        tkinter = types.ModuleType('tkinter')
        tkinter.messagebox = Mock()
        tkinter.messagebox.askokcancel.side_effect = RuntimeError('dialog failed')
        with patch.dict(sys.modules, {'tkinter': tkinter}):
            app.poll()
        app.controller.resolve.assert_called_once_with(False)
        app.root.after.assert_called_once_with(100, app.poll)
        app.log.assert_called_once()

    def test_adapter_calls_upstream_confirmation_under_original_cli_lock(self):
        from diskos_installer import __main__ as upstream
        from diskos_installer import service
        # Run the actual CLI dispatch and original _cli_confirm. Only the service
        # body is mocked; it asks through its provided callback, as real diskOS does.
        for command, service_name in [('install', 'do_install'), ('restore-stock', 'do_restore')]:
            with self.subTest(command=command):
                original_confirm, original_reporter = gui.ui.confirm, upstream.CLIReporter
                q, confirm = queue.Queue(), Mock(return_value=False)
                def operation(params, reporter, gate):
                    self.assertEqual(params['firmware'], '/verified.zip')
                    if command == 'install':
                        self.assertTrue(params['no_ota'])
                        self.assertEqual(params['variant'], 'public')
                    reporter.progress(3, 4)
                    self.assertFalse(gate({'action': command, 'requires': 'full V2.57 kernel + recovery',
                                           'consequence': 'Keep connected'}))
                    return {'ok': False, 'aborted': True}
                with patch.object(upstream, '_Lock') as lock, patch.object(gui.cli.recipe, 'component_manifest', return_value={}), patch.object(upstream.flasher, 'flash_eligible', return_value=True), patch.object(service, service_name, side_effect=operation) as run:
                    result = gui.DiskOSBackend().run(command, Path('/verified.zip'), q, confirm)
                self.assertEqual(result, 3)
                lock.return_value.__enter__.assert_called_once()
                run.assert_called_once()
                confirm.assert_called_once()
                self.assertIn('full V2.57 kernel + recovery', confirm.call_args.args[0])
                self.assertIn('Proceed?', confirm.call_args.args[0])
                self.assertIn(('progress', {'completed': 3, 'total': 4}), list(q.queue))
                self.assertIs(gui.ui.confirm, original_confirm)
                self.assertIs(upstream.CLIReporter, original_reporter)

    def test_adapter_restores_hooks_after_error(self):
        from diskos_installer import __main__ as upstream
        original_confirm, original_reporter = gui.ui.confirm, upstream.CLIReporter
        with patch.object(gui.cli, 'run_diskos', side_effect=ValueError('failure')):
            with self.assertRaises(ValueError):
                gui.DiskOSBackend().run('install', Path('/verified.zip'), queue.Queue(), Mock())
        self.assertIs(gui.ui.confirm, original_confirm)
        self.assertIs(upstream.CLIReporter, original_reporter)

    @patch.object(gui.platform_probe, 'host', lambda: ('macos', 'arm64'))
    def test_no_firmware_source_cannot_fall_back_to_terminal_input(self):
        with patch.object(gui.cli, 'obtain_firmware') as obtain:
            with self.assertRaises(ValueError):
                gui.DiskOSBackend().obtain('install', None, False, threading.Event(), threading.Lock())
            obtain.assert_not_called()

    def test_app_host_gate_rejects_other_platforms(self):
        for tags, system, machine in [(['macos-arm64'], 'linux', 'arm64'),
                                       (['windows-x86_64'], 'darwin', 'arm64'),
                                       (['macos-arm64'], 'darwin', 'x86_64')]:
            with patch.object(package.sys, 'platform', system), patch.object(package.platform, 'machine', return_value=machine):
                with self.assertRaises(ValueError):
                    package.check_app_host(tags)

    def test_native_app_host_accepts_all_targets_or_mac_only(self):
        with patch.object(package.sys, 'platform', 'darwin'), patch.object(package.platform, 'machine', return_value='arm64'), patch.dict(sys.modules, tkinter=Mock()):
            package.check_app_host(None)
            package.check_app_host(['macos-arm64'])

    def test_app_packaging_installs_hash_checked_wheels_then_freezes_signs_and_zips(self):
        with tempfile.TemporaryDirectory() as temporary:
            out = Path(temporary)
            stage = out / 'staged-release'
            stage.mkdir()
            notice = 'Privacy and support.txt'
            (stage / notice).write_bytes(b'Offline guide')
            app_name = f'{package.PRODUCT_NAME} Installer.app'

            def simulate(command, **kwargs):
                if 'PyInstaller' in command:
                    dist = Path(command[command.index('--distpath') + 1])
                    (dist / app_name).mkdir(parents=True)
                    (dist / app_name / 'executable').write_bytes(b'app')
                    (dist / 'unbundled').write_bytes(b'exclude')
                elif command[0] == '/usr/bin/ditto':
                    self.assertNotIn('--keepParent', command)
                    delivery = Path(command[-2])
                    self.assertEqual({p.name for p in delivery.iterdir()}, {app_name, notice})
                    self.assertEqual((delivery / notice).read_bytes(), b'Offline guide')
                    self.assertEqual((delivery / app_name / 'executable').read_bytes(), b'app')

            with patch.object(package.subprocess, 'run', side_effect=simulate) as run:
                package.build_app(stage, out, 'app.zip')
            commands = [call.args[0] for call in run.call_args_list]
            self.assertEqual(commands[0][1:3], ['-m', 'venv'])
            self.assertIn('--require-hashes', commands[1])
            self.assertIn('--only-binary=:all:', commands[1])
            self.assertIn(str(package.ROOT / 'installer/requirements.txt'), commands[1])
            self.assertIn(str(package.ROOT / 'installer/requirements-build.txt'), commands[1])
            self.assertIn('PyInstaller', commands[2])
            self.assertEqual(run.call_args_list[2].kwargs['env']['SPOTIDISC_STAGE'], str(out / 'staged-release'))
            self.assertEqual(commands[3][1], str(package.ROOT / 'installer/sign_macos.py'))
            self.assertEqual(commands[4][:3], ['/usr/bin/ditto', '-c', '-k'])
            self.assertEqual(commands[4][-1], str(out / 'app.zip'))

    def test_tk_confirmation_defaults_cancel_and_close_is_blocked_while_running(self):
        # Widget-free test of Tk's polling/dialog boundary, including its default.
        controller = Mock()
        controller.events = queue.Queue()
        controller.events.put(('confirm', {'summary': 'Full V2.57 summary'}))
        controller.state = 'confirm'
        controller.worker = Mock()
        app = gui.App.__new__(gui.App)
        app.root, app.controller = Mock(), controller
        app.started, app.inputs = None, []
        app.cancel_button, app.status, app.bar = Mock(), Mock(), Mock()
        boxes = types.SimpleNamespace(askokcancel=Mock(return_value=False), showwarning=Mock())
        tkinter = types.ModuleType('tkinter')
        tkinter.messagebox = boxes
        with patch.dict(sys.modules, {'tkinter': tkinter}):
            app.poll()
            controller.resolve.assert_called_once_with(False)
            self.assertEqual(boxes.askokcancel.call_args.kwargs['default'], 'cancel')
            self.assertEqual(boxes.askokcancel.call_args.args[1], 'Full V2.57 summary')
            app.close()
            app.root.destroy.assert_not_called()
            boxes.showwarning.assert_called_once()

    def test_signing_without_credentials_is_off_and_partial_credentials_fail(self):
        with patch.object(sign_macos.subprocess, 'run') as run, patch('sys.stdout', io.StringIO()):
            sign_macos.sign(Path('/unused.app'), {})
            run.assert_not_called()
            for env in [{'SPOTIDISC_CODESIGN_IDENTITY': 'x'}, {'SPOTIDISC_NOTARY_PROFILE': 'x'}]:
                with self.assertRaises(ValueError):
                    sign_macos.sign(Path('/unused.app'), env)
            run.assert_not_called()

    def test_signing_orders_nested_code_then_app_and_requires_accepted_notary(self):
        with tempfile.TemporaryDirectory() as temporary:
            app = Path(temporary) / 'Test.app'
            binary = app / 'Contents/MacOS/Test'
            binary.parent.mkdir(parents=True)
            binary.write_bytes(b'\xcf\xfa\xed\xfe' + b'fixture')
            env = {'SPOTIDISC_CODESIGN_IDENTITY': 'Developer ID Application: Fixture', 'SPOTIDISC_NOTARY_PROFILE': 'fixture'}
            with patch.object(sign_macos.subprocess, 'run', return_value=subprocess.CompletedProcess([], 0, '{"status":"Accepted"}')) as run:
                sign_macos.sign(app, env)
            commands = [call.args[0] for call in run.call_args_list]
            self.assertEqual(commands[0][-1], str(binary))
            self.assertEqual(commands[1][-1], str(app))
            self.assertEqual(commands[-1][:2], ['spctl', '--assess'])
            with patch.object(sign_macos.subprocess, 'run', return_value=subprocess.CompletedProcess([], 0, '{"status":"Invalid"}')) as run:
                with self.assertRaisesRegex(ValueError, 'did not accept'):
                    sign_macos.sign(app, env)
                self.assertFalse(any('staple' in call.args[0] for call in run.call_args_list))


if __name__ == '__main__':
    unittest.main()
