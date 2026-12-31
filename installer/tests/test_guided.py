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

    def test_firmware_failure_allows_verified_local_retry_before_usb(self):
        for command in ('install', 'restore-stock'):
            with self.subTest(command=command), tempfile.TemporaryDirectory() as home, \
                 patch.object(gui.cli, 'require_flash_host'), patch.object(gui.cli, 'check_portable_tools'), \
                 patch.object(gui.cli, 'check_install_components'), patch.object(Path, 'home', return_value=Path(home)), \
                 patch.object(gui.cli.recipe, 'FIRMWARE_SHA256', hashlib.sha256(b'official').hexdigest()), \
                 patch('urllib.request.urlopen', side_effect=TimeoutError('offline')) as fetch:
                controller = gui.Controller()
                controller.backend.count = Mock(return_value=1)
                controller.backend.driver_ready = Mock(return_value=True)
                controller.backend.run = Mock(return_value=0)
                source = Path(home) / 'local.zip'
                source.write_bytes(b'wrong')
                for path in (None, source):
                    controller.start(command, path, download=path is None)
                    self.finish(controller)
                    self.assertEqual(controller.state, 'firmware_failed')
                    self.assertIn(controller.state, gui.Controller.TERMINAL)
                    controller.backend.count.assert_not_called()
                    controller.backend.run.assert_not_called()
                source.write_bytes(b'official')
                controller.start(command, source)
                self.finish(controller)
                self.assertEqual(controller.state, 'done')
                self.assertEqual(controller.backend.run.call_args.args[:2], (command, source.resolve()))
                fetch.assert_called_once()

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
                    self.assertEqual(controller.state, 'firmware_failed')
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

    def test_windows_install_stops_with_a_clear_message_when_the_driver_is_missing(self):
        backend = self.backend()
        backend.driver_ready.return_value = False
        with patch.object(gui, 'WINDOWS', True):
            controller = gui.Controller(backend)
            controller.start('install', download=True)
            self.finish(controller)
        self.assertEqual(controller.state, 'failed')
        backend.run.assert_not_called()
        backend.setup_driver.assert_not_called()
        message = self.wait_event(controller, 'state')
        while message['state'] != 'failed':
            message = self.wait_event(controller, 'state')
        self.assertIn('Set Up USB Driver', message['message'])
        self.assertIn('Nothing was written', message['message'])

    def test_mac_never_reads_the_windows_driver_state(self):
        backend = self.backend()
        with patch.object(gui, 'WINDOWS', False):
            controller = gui.Controller(backend)
            controller.start('install', download=True)
            self.finish(controller)
            self.assertEqual(controller.state, 'done')
            backend.driver_ready.assert_not_called()
            with self.assertRaises(ValueError):
                controller.start_driver()
            backend.setup_driver.assert_not_called()

    def test_driver_setup_is_separate_confirmed_and_never_flashes(self):
        for answer, result, final in [
                (False, {'aborted': True, 'message': 'Cancelled'}, 'cancelled'),
                (True, {'message': 'Ready'}, 'done'),
                (True, {'message': 'Restart Windows', 'reboot_required': True}, 'restart')]:
            with self.subTest(answer=answer):
                backend, release = self.backend(), threading.Event()
                def setup(events, confirm):
                    release.wait(3)
                    self.assertEqual(confirm('Set up the Disc\'s WinUSB driver?'), answer)
                    return result
                backend.setup_driver.side_effect = setup
                with patch.object(gui, 'WINDOWS', True):
                    controller = gui.Controller(backend)
                    controller.start_driver()
                    self.assertEqual(controller.state, 'driver')
                    # Busy and not cancellable: no second run, install or close while the driver changes.
                    self.assertFalse(controller.cancel())
                    with self.assertRaises(ValueError):
                        controller.start('install', download=True)
                    with self.assertRaises(ValueError):
                        controller.start_driver()
                    release.set()
                    data = self.wait_event(controller, 'confirm')
                    self.assertTrue(data['driver'])
                    self.assertEqual(controller.state, 'confirm')
                    self.assertFalse(controller.cancel())
                    controller.resolve(answer)
                    self.finish(controller)
                self.assertEqual(controller.state, final)
                backend.obtain.assert_not_called()
                backend.count.assert_not_called()
                backend.run.assert_not_called()

    def test_driver_setup_failure_is_reported_without_retry(self):
        backend = self.backend()
        backend.setup_driver.side_effect = ValueError('[E118] Windows administrator approval was cancelled')
        with patch.object(gui, 'WINDOWS', True):
            controller = gui.Controller(backend)
            controller.start_driver()
            self.finish(controller)
        self.assertEqual(controller.state, 'failed')
        backend.setup_driver.assert_called_once()
        self.assertEqual(gui.stage_text('failed', gui.DRIVER, '[E118] approval cancelled')[0], 'Driver setup stopped')

    def test_driver_adapter_preserves_restart_instructions_without_firmware(self):
        from diskos_installer import __main__ as upstream, windows_usb
        q, confirm = queue.Queue(), Mock(return_value=True)
        restart = {'reboot_required': True, 'message': 'Restart Windows, then reconnect the DISC.'}

        def setup(report, ask):
            self.assertTrue(ask())
            return restart

        with (patch.object(upstream, '_Lock') as lock,
              patch.object(windows_usb, 'setup_driver', side_effect=setup),
              patch.object(gui.cli, 'obtain_firmware') as obtain):
            self.assertEqual(gui.DiskOSBackend().setup_driver(q, confirm), restart)
        lock.return_value.__enter__.assert_called_once()
        lock.return_value.__exit__.assert_called_once()
        obtain.assert_not_called()
        self.assertIn('WinUSB', confirm.call_args.args[0])
        title, message, *_ = gui.stage_text('restart', gui.DRIVER, restart['message'])
        self.assertEqual(title, 'Restart Windows')
        self.assertEqual(message, restart['message'])

    def test_driver_ready_reads_only_the_windows_inventory(self):
        from diskos_installer import windows_usb
        backend = gui.DiskOSBackend()
        for state, ready in [('winusb', True), ('driver', False)]:
            with patch.object(windows_usb, 'inventory', return_value={'state': state, 'count': 1}):
                self.assertIs(backend.driver_ready(), ready)
        with patch.object(windows_usb, 'inventory', side_effect=OSError(5, 'denied')):
            with self.assertRaisesRegex(ValueError, 'Reconnect the DISC'):
                backend.driver_ready()

    def test_desktop_wording_follows_the_host(self):
        for windows, word in [(False, 'Mac'), (True, 'PC')]:
            with self.subTest(word=word), patch.object(gui, 'WINDOWS', windows):
                text = '\n'.join(line for state in ('welcome', 'waiting', 'running')
                                  for line in gui.stage_text(state, 'install')[2])
                self.assertIn(f'keep the {word} awake', text)
                self.assertIn(f'into this {word}', text)
                self.assertIn(f'the {word} awake', text)
                self.assertNotIn('PC' if word == 'Mac' else 'Mac', text)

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

    def headless_app(self, controller):
        """App's event handling without a display: every widget is a Mock."""
        app = gui.App.__new__(gui.App)
        app.controller, app.root, app.log = controller, Mock(), Mock()
        app.started, app.inputs, app.message = None, [], ''
        for name in ('status', 'bar', 'cancel_button', 'elapsed', 'render', 'open_details'):
            setattr(app, name, Mock())
        return app

    def test_long_recovery_message_stays_in_scrollable_details(self):
        from diskos_installer.errors import WAIT_THEN_RECOVER
        message = '[E301] UNKNOWN ' + 'line of diagnostic output\n' * 35 + WAIT_THEN_RECOVER
        app = self.headless_app(gui.Controller(self.backend()))
        app.controller._state('failed', message)
        tkinter = types.ModuleType('tkinter')
        tkinter.messagebox = Mock()
        with patch.dict(sys.modules, {'tkinter': tkinter}):
            app.poll()
        headline, summary, lines, _ = gui.stage_text('failed', 'install', app.message)
        self.assertEqual(headline, 'Installer stopped')
        self.assertIn('E301', summary)
        self.assertIn('details', summary)
        self.assertIn('at least 25 minutes', summary)
        self.assertLess(len(summary), 150)
        app.log.assert_called_once_with(message)
        app.open_details.assert_called_once_with()

    def test_broken_confirmation_dialog_declines_and_keeps_polling(self):
        app = self.headless_app(Mock(state='confirm', events=queue.Queue()))
        app.controller.events.put(('confirm', {'summary': 'fixture'}))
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

    def test_native_app_host_accepts_target_sets_including_mac(self):
        with patch.object(package.sys, 'platform', 'darwin'), patch.object(package.platform, 'machine', return_value='arm64'), patch.dict(sys.modules, tkinter=Mock()):
            package.check_app_host(None)
            package.check_app_host(['macos-arm64'])
            package.check_app_host(['macos-arm64', 'linux-x86_64'])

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
        app = self.headless_app(controller)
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



class FakeController:
    """Stands in for Controller in the real window: records requests, never touches USB or firmware."""
    def __init__(self):
        self.events, self.state, self.worker = queue.Queue(), 'welcome', None
        self.requests, self.answers, self.cancels = [], [], 0

    def start(self, command, path=None, download=False):
        self.requests.append((command, path, download))
        self.emit('preparing', 'Checking / downloading the official FiiO V2.57 zip…')

    def cancel(self):
        self.cancels += 1
        return True

    def resolve(self, accepted):
        self.answers.append(accepted)
        return True

    def start_driver(self):
        self.requests.append(('setup-driver',))
        self.emit('driver', 'Checking the USB driver. Nothing is flashed.')

    def emit(self, state, message=''):
        self.state = state
        self.events.put(('state', {'state': state, 'message': message or state}))


class WindowFixture(unittest.TestCase):
    """Drives the real Tk window with a fake controller."""
    windows = False
    def setUp(self):
        try:
            import tkinter
            self.root = tkinter.Tk()
        except ImportError as error:
            self.skipTest(f'no Tk: {error}')
        except tkinter.TclError as error:
            self.skipTest(f'no display for Tk: {error}')
        self.addCleanup(self.root.destroy)
        self.addCleanup(lambda: [self.root.tk.call('after', 'cancel', job) for job in self.root.tk.splitlist(
            self.root.tk.call('after', 'info'))])   # poll() reschedules itself.
        self.root.withdraw()
        host = patch.object(gui, 'WINDOWS', self.windows)
        host.start()
        self.addCleanup(host.stop)
        self.controller = FakeController()
        self.app = gui.App(self.root, self.controller)

    def poll(self):
        self.app.poll()
        self.root.update_idletasks()

    def shown(self, widget):
        while widget is not self.root:
            if not widget.winfo_manager():
                return False
            widget = widget.master
        return True

    def text(self):
        from tkinter import ttk
        found, stack = [], [self.root]
        while stack:
            widget = stack.pop()
            stack.extend(widget.winfo_children())
            if isinstance(widget, (ttk.Label, ttk.Button, ttk.Checkbutton)) and self.shown(widget):
                found.append(str(widget.cget('text')))
        return '\n'.join(found)

    def disabled(self, widget):
        return widget.instate(['disabled'])


    def check_start_copy(self):
        """The start view keeps what the user must know and nothing else, on either host."""
        text = self.text()
        for phrase in ('Install Riffnook', 'Your DISC must already run FiiO V2.57.', 'Charge', 'back up',
                       'About 20 minutes', 'several GB', 'Spotify Premium required',
                       'You’ll confirm before anything is written to the DISC.', 'Restore Stock Firmware'):
            self.assertEqual(text.count(phrase), 1, phrase)
        self.assertEqual(text.count('V2.57'), 1)
        for phrase in ('pre-release', 'unofficial', 'affiliated', 'endorsed', 'kernel', 'recovery',
                       'downloads official', 'zip'):
            self.assertNotIn(phrase, text.lower())
        self.app.alternate.invoke()
        text = self.text()
        self.assertIn('About 20 minutes', text)
        self.assertIn('You’ll confirm before anything is written to the DISC.', text)
        for phrase in ('Premium', 'must already run', 'unofficial', 'Pre-release'):
            self.assertNotIn(phrase, text)
        self.app.alternate.invoke()
        self.assertEqual(self.app.headline.cget('text'), 'Install Riffnook')


class GuidedWindow(WindowFixture):
    def test_start_view_keeps_every_prerequisite_and_offers_one_main_action(self):
        self.assertEqual((self.app.icon.width(), self.app.icon.height()), (48, 48))
        self.assertEqual(self.app.icon.get(24, 14), (27, 25, 22))
        self.assertEqual(self.app.icon.get(27, 32), (187, 73, 38))
        self.assertEqual(self.app.icon.get(32, 32), (242, 238, 230))
        self.check_start_copy()
        self.assertIn('Mac awake', self.text())
        self.assertEqual(self.app.primary.cget('text'), 'Download Firmware')
        self.assertEqual(str(self.app.primary.cget('default')), 'active')
        for hidden in (self.app.zip_button, self.app.cancel_button, self.app.again, self.app.activity, self.app.details_frame):
            self.assertFalse(self.shown(hidden))
        self.assertLessEqual(self.root.winfo_reqwidth(), 560)

    def test_wide_subtitle_wraps_inside_the_welcome_window(self):
        from tkinter import font
        wide = font.nametofont('TkDefaultFont', root=self.root).copy()
        wide.configure(size=18)
        self.app.subtitle.configure(font=wide)
        self.root.update_idletasks()
        self.assertLessEqual(self.root.winfo_reqwidth(), 560)
        self.assertGreater(self.app.subtitle.winfo_reqheight(), wide.metrics('linespace'))

    def test_main_action_uses_the_verified_official_download_then_locks_inputs(self):
        self.app.primary.invoke()
        self.assertEqual(self.controller.requests, [('install', None, True)])
        self.poll()
        self.assertEqual(self.app.headline.cget('text'), 'Preparing firmware')
        self.assertIn('Nothing is written to the DISC yet', self.text())
        self.assertNotIn('back up', self.text())
        self.assertFalse(self.shown(self.app.primary))
        self.assertTrue(all(self.disabled(widget) for widget in self.app.inputs))
        self.assertTrue(self.shown(self.app.cancel_button))
        self.assertFalse(self.disabled(self.app.cancel_button))
        self.app.cancel_button.invoke()
        self.assertEqual(self.controller.cancels, 1)

    def fail_firmware(self, message='Could not download the firmware. Check your connection.'):
        self.controller.emit('firmware_failed', message)
        self.poll()

    def choose(self, path):
        with patch('tkinter.filedialog.askopenfilename', return_value=path) as ask:
            self.app.zip_button.invoke()
        return ask

    def test_failed_download_reveals_retry_and_local_zip_for_each_operation(self):
        for command in ('install', 'restore-stock'):
            with self.subTest(command=command):
                self.controller.requests.clear()
                if command == 'restore-stock':
                    self.app.alternate.invoke()
                self.app.primary.invoke()
                self.poll()
                self.assertFalse(self.shown(self.app.zip_button))
                self.fail_firmware()
                self.assertEqual(self.app.headline.cget('text'), 'Firmware download failed')
                for phrase in ('Nothing was written to the DISC', 'FiiO V2.57 ZIP'):
                    self.assertIn(phrase, self.text())
                self.assertEqual(self.app.primary.cget('text'), 'Retry Download')
                self.assertEqual(self.app.zip_button.cget('text'), 'Choose ZIP…')
                for button in (self.app.primary, self.app.zip_button, self.app.again):
                    self.assertTrue(self.shown(button))
                    self.assertFalse(self.disabled(button))
                self.assertFalse(self.shown(self.app.alternate))
                self.assertTrue(self.disabled(self.app.alternate))
                self.assertFalse(self.shown(self.app.details_frame))
                self.assertLessEqual(self.root.winfo_reqwidth(), 560)
                self.app.primary.invoke()
                self.assertEqual(self.controller.requests, [(command, None, True)] * 2)
                self.fail_firmware()
                self.app.again.invoke()
                self.assertEqual(self.app.primary.cget('text'), 'Download Firmware')
                self.assertFalse(self.shown(self.app.zip_button))

    def test_invalid_zip_can_be_reselected_and_is_never_reused(self):
        first, second = '/Users/someone/wrong.zip', '/Users/someone/right.zip'
        self.app.primary.invoke()
        self.fail_firmware()
        self.choose(first)
        self.assertEqual(self.controller.requests[1:], [('install', Path(first), False)])
        self.fail_firmware(f'Could not read {first}')
        self.assertEqual(self.app.headline.cget('text'), 'That ZIP can’t be used')
        self.assertIn('official FiiO V2.57 ZIP', self.text())
        self.assertNotIn('/Users/someone', self.text())
        self.choose(second)
        self.assertEqual(self.controller.requests[-1], ('install', Path(second), False))
        self.fail_firmware()
        self.app.primary.invoke()
        self.assertEqual(self.controller.requests[-1], ('install', None, True))
        self.fail_firmware()
        self.assertEqual(self.app.headline.cget('text'), 'Firmware download failed')
        self.choose(first)
        self.fail_firmware()
        self.app.again.invoke()
        self.app.primary.invoke()
        self.assertEqual(self.controller.requests[-1], ('install', None, True))

    def test_cancelling_the_zip_chooser_changes_nothing(self):
        self.app.primary.invoke()
        self.fail_firmware()
        for empty in ('', ()):
            self.choose(empty).assert_called_once()
            self.assertEqual(len(self.controller.requests), 1)
            self.assertEqual(self.app.headline.cget('text'), 'Firmware download failed')
            self.assertFalse(self.disabled(self.app.zip_button))

    def test_zip_chooser_is_unreachable_outside_a_firmware_failure(self):
        for state in ('welcome', 'preparing', 'waiting', 'confirm', 'running', 'failed', 'cancelled', 'done'):
            with self.subTest(state=state):
                self.controller.emit(state)
                self.poll()
                self.choose('/x.zip').assert_not_called()
                with patch('tkinter.filedialog.askopenfilename', return_value='/x.zip') as ask:
                    self.app.choose_zip()
                ask.assert_not_called()
                self.assertEqual(self.controller.requests, [])

    def test_zip_is_ignored_if_the_state_changed_while_choosing(self):
        self.app.primary.invoke()
        self.fail_firmware()

        def retry_then_choose(**_options):
            self.app.start()
            return '/x.zip'
        with patch('tkinter.filedialog.askopenfilename', side_effect=retry_then_choose):
            self.app.zip_button.invoke()
        self.assertEqual(self.controller.requests, [('install', None, True)] * 2)

    def test_return_only_triggers_a_visible_download_action(self):
        self.root.deiconify()
        self.root.update()

        def press():
            self.root.focus_force()
            self.root.update()
            self.root.event_generate('<Return>')
            self.root.update()
        press()
        self.assertEqual(self.controller.requests, [('install', None, True)])
        for state in ('preparing', 'waiting', 'confirm', 'running', 'failed', 'cancelled', 'restart', 'done'):
            self.controller.emit(state)
            self.poll()
            press()
            self.assertEqual(len(self.controller.requests), 1, state)
        self.fail_firmware()
        press()
        self.assertEqual(self.controller.requests, [('install', None, True)] * 2)

    def test_long_firmware_error_stays_short_and_points_to_details(self):
        message = 'Download failed. ' + 'diagnostic ' * 40
        self.app.primary.invoke()
        self.fail_firmware(message)
        self.assertNotIn(message, self.text())
        self.assertIn('Show details', self.text())
        self.assertIn(message.strip(), self.app.details.get('1.0', 'end'))

    def test_restore_is_a_separate_flow_with_its_own_warning(self):
        self.app.alternate.invoke()
        text = self.text()
        self.assertEqual(self.app.headline.cget('text'), 'Restore stock firmware')
        for phrase in ('Saved files and your Spotify login stay', 'sign out in Riffnook', 'Charge', 'back up',
                       'Mac awake', 'Back to Install'):
            self.assertIn(phrase, text)
        self.assertEqual(self.app.primary.cget('text'), 'Download Firmware')
        self.assertNotIn('ZIP', text)
        self.app.alternate.invoke()
        self.assertEqual(self.app.headline.cget('text'), 'Install Riffnook')
        self.app.alternate.invoke()
        self.app.primary.invoke()
        self.assertEqual(self.controller.requests, [('restore-stock', None, True)])

    def test_usb_wait_shows_only_flash_mode_steps(self):
        self.app.primary.invoke()
        self.controller.emit('waiting', 'Power OFF the DISC. Waiting for exactly one DISC in flash mode (a108:eaef)…')
        self.poll()
        text = self.text()
        for phrase in ('Connect the DISC in flash mode', 'Power off the DISC', 'Hold Volume Down',
                       'plug the DISC into this Mac', 'only one DISC', 'Waiting for one DISC'):
            self.assertIn(phrase, text)
        for phrase in ('back up', 'Firmware', 'Download'):
            self.assertNotIn(phrase, text)
        self.assertFalse(self.disabled(self.app.cancel_button))
        self.assertIn('a108:eaef', self.app.details.get('1.0', 'end'))

    def test_confirmation_uses_a_modal_that_defaults_to_cancel(self):
        self.controller.emit('confirm')
        self.controller.events.put(('confirm', {'summary': 'Full V2.57 summary\nProceed?'}))
        with patch('tkinter.messagebox.askokcancel', return_value=False) as ask:
            self.poll()
        self.assertEqual(ask.call_args.args[1], 'Full V2.57 summary\nProceed?')
        self.assertEqual(ask.call_args.kwargs['default'], 'cancel')
        self.assertEqual(ask.call_args.kwargs['icon'], 'warning')
        self.assertEqual(self.controller.answers, [False])
        self.assertIn('Cancel is the default', self.text())
        self.assertFalse(self.shown(self.app.cancel_button))

    def test_running_cannot_be_cancelled_or_closed(self):
        self.app.primary.invoke()
        self.controller.emit('running')
        self.controller.worker = Mock(is_alive=Mock(return_value=True))
        self.poll()
        text = self.text()
        for phrase in ('Installing Riffnook', 'about 20 minutes', 'Keep the DISC connected', 'Mac awake'):
            self.assertIn(phrase, text)
        self.assertFalse(self.shown(self.app.cancel_button))
        self.assertTrue(all(self.disabled(widget) for widget in self.app.inputs))
        with patch('tkinter.messagebox.showwarning') as warn:
            self.app.close()
        warn.assert_called_once()
        self.assertTrue(self.root.winfo_exists())

    def test_hidden_keyboard_actions_cannot_restart_or_hide_a_failed_run(self):
        self.app.primary.invoke()
        self.controller.emit('failed', 'Uncertain write')
        self.poll()
        self.app.primary.invoke()
        self.app.start()
        self.assertEqual(len(self.controller.requests), 1)
        self.assertTrue(all(self.disabled(widget) for widget in self.app.inputs))
        self.app.again.invoke()
        self.app.primary.invoke()
        self.assertTrue(self.disabled(self.app.again))
        self.app.again.invoke()
        self.app.start_over()
        self.controller.emit('failed', 'Uncertain write')
        self.poll()
        self.assertEqual(self.app.headline.cget('text'), 'Installer stopped')
        self.assertTrue(self.shown(self.app.details_frame))

    def test_resized_window_keeps_actions_in_bounds_after_cancelling(self):
        self.root.deiconify()
        self.app.primary.invoke()
        self.poll()
        self.root.geometry('650x277')
        self.root.update()
        self.controller.emit('cancelled')
        self.poll()
        self.app.again.invoke()
        self.root.update()
        for button in (self.app.primary, self.app.alternate):
            self.assertTrue(button.winfo_ismapped())
            bottom = button.winfo_rooty() + button.winfo_height()
            self.assertLessEqual(bottom, self.root.winfo_rooty() + self.root.winfo_height())

    def test_failure_opens_scrollable_details_and_never_offers_a_retry(self):
        from diskos_installer.errors import WAIT_THEN_RECOVER
        message = '[E301] UNKNOWN ' + 'line of diagnostic output\n' * 35 + WAIT_THEN_RECOVER
        self.app.primary.invoke()
        self.controller.emit('failed', message)
        self.poll()
        self.assertEqual(self.app.headline.cget('text'), 'Installer stopped')
        self.assertIn('at least 25 minutes', self.app.intro.cget('text'))
        self.assertTrue(self.shown(self.app.details_frame))
        self.assertIn(message, self.app.details.get('1.0', 'end'))
        self.assertFalse(self.shown(self.app.primary))
        self.assertEqual(self.app.again.cget('text'), 'Start Over')
        self.app.again.invoke()
        self.assertEqual(self.app.headline.cget('text'), 'Install Riffnook')
        self.assertEqual(len(self.controller.requests), 1)
        self.assertFalse(self.shown(self.app.details_frame))

    def test_done_shows_the_next_steps_for_each_operation(self):
        self.app.primary.invoke()
        self.controller.emit('done')
        self.poll()
        text = self.text()
        for phrase in ('Riffnook is installed', 'Power-cycle the DISC', 'Join Wi-Fi', 'https://spotify.com/pair',
                       'Spotify Premium is required'):
            self.assertIn(phrase, text)
        self.assertEqual(self.app.again.cget('text'), 'Done')
        with patch.object(self.app, 'close') as close:
            self.app.again.invoke()
            close.assert_called_once()

    def test_restore_done_skips_sign_in_instructions(self):
        self.app.alternate.invoke()
        self.app.primary.invoke()
        self.controller.emit('done')
        self.poll()
        self.assertIn('Stock firmware restored', self.text())
        self.assertIn('not erased', self.text())
        self.assertNotIn('spotify.com/pair', self.text())

    def test_cancelled_reports_what_happened(self):
        self.app.primary.invoke()
        self.controller.emit('cancelled', 'Cancelled at the upstream confirmation. Nothing flashed.')
        self.poll()
        self.assertIn('Nothing flashed', self.text())
        self.assertTrue(self.shown(self.app.again))

    def test_download_status_and_progress_reach_the_window(self):
        self.app.primary.invoke()
        self.controller.events.put(('status', {'message': 'Downloading FiiO V2.57… 42%'}))
        self.controller.events.put(('progress', {'completed': 42, 'total': 100}))
        self.poll()
        self.assertEqual(self.app.status.cget('text'), 'Downloading FiiO V2.57… 42%')
        self.assertEqual(str(self.app.bar.cget('mode')), 'determinate')
        self.assertEqual(float(self.app.bar.cget('value')), 42.0)

    def test_start_errors_are_shown_and_leave_the_start_view(self):
        self.controller.start = Mock(side_effect=ValueError('An installation is already active.'))
        with patch('tkinter.messagebox.showerror') as error:
            self.app.primary.invoke()
        self.assertIn('already active', error.call_args.args[1])
        self.assertEqual(self.app.headline.cget('text'), 'Install Riffnook')

    def test_mac_has_no_driver_step(self):
        self.assertFalse(hasattr(self.app, 'driver_button'))
        self.assertNotIn('USB driver', self.text())

    def test_details_are_collapsed_until_asked_and_bounded(self):
        self.assertFalse(self.shown(self.app.details_toggle))
        self.app.primary.invoke()
        self.poll()
        self.assertTrue(self.shown(self.app.details_toggle))
        self.assertFalse(self.shown(self.app.details_frame))
        self.app.details_toggle.invoke()
        self.assertTrue(self.shown(self.app.details_frame))
        for number in range(400):
            self.app.log(f'line {number}')
        lines = int(self.app.details.index('end-1c').split('.')[0])
        self.assertLessEqual(lines, 301)
        self.assertIn('line 399', self.app.details.get('1.0', 'end'))
        self.app.details_toggle.invoke()
        self.assertFalse(self.shown(self.app.details_frame))


class WindowsWindow(WindowFixture):
    windows = True

    def test_windows_driver_step_is_separate_fits_and_never_starts_a_flash(self):
        app = self.app
        self.check_start_copy()
        text = self.text()
        for phrase in ('PC awake', 'First use only', 'Volume Down', 'Set Up USB Driver…', 'Download Firmware'):
            self.assertIn(phrase, text)
        self.assertNotIn('Mac', text)
        self.assertNotIn('ZIP', text)
        self.root.deiconify()
        self.root.update()
        self.assertLessEqual(self.root.winfo_reqwidth(), 560)
        for button in (app.driver_button, app.primary, app.alternate):
            self.assertTrue(button.winfo_ismapped())
            self.assertGreaterEqual(button.winfo_rootx(), self.root.winfo_rootx())
            self.assertLessEqual(button.winfo_rootx() + button.winfo_width(),
                                 self.root.winfo_rootx() + self.root.winfo_width())
            self.assertLessEqual(button.winfo_rooty() + button.winfo_height(),
                                 self.root.winfo_rooty() + self.root.winfo_height())
        app.driver_button.invoke()
        self.assertEqual(self.controller.requests, [('setup-driver',)])
        self.poll()
        self.assertEqual(app.headline.cget('text'), 'Setting up the USB driver')
        self.assertTrue(all(self.disabled(widget) for widget in app.inputs))
        self.assertFalse(self.shown(app.cancel_button))
        self.controller.worker = Mock(is_alive=Mock(return_value=True))
        with patch('tkinter.messagebox.showwarning') as warn:
            app.close()
        warn.assert_called_once()
        self.controller.emit('confirm')
        self.controller.events.put(('confirm', {'summary': "Set up the Disc's WinUSB driver?", 'driver': True}))
        with patch('tkinter.messagebox.askokcancel', return_value=False) as ask:
            self.poll()
        self.assertEqual(ask.call_args.args[0], 'Set up USB driver')
        self.assertEqual(ask.call_args.kwargs['default'], 'cancel')
        self.assertEqual(self.controller.answers, [False])
        self.assertEqual(app.headline.cget('text'), 'Confirm driver setup')
        self.controller.worker = None
        self.controller.emit('done', 'USB driver ready. No flash has started.')
        self.poll()
        self.assertEqual(app.headline.cget('text'), 'USB driver is ready')
        self.assertEqual(app.again.cget('text'), 'Back to Setup')
        with patch.object(app, 'close') as close:
            app.again.invoke()
            close.assert_not_called()
        self.assertEqual(app.headline.cget('text'), 'Install Riffnook')
        self.assertFalse(self.disabled(app.primary))
        self.assertEqual(self.controller.requests, [('setup-driver',)])

    def test_windows_firmware_failure_offers_recovery_without_the_driver_step(self):
        app = self.app
        app.primary.invoke()
        self.controller.emit('firmware_failed', 'Download failed.')
        self.poll()
        self.root.deiconify()
        self.root.update()
        self.assertFalse(self.shown(app.driver_button))
        self.assertTrue(self.disabled(app.driver_button))
        for button in (app.primary, app.zip_button, app.again):
            self.assertTrue(button.winfo_ismapped())
            self.assertGreaterEqual(button.winfo_rootx(), self.root.winfo_rootx())
            self.assertLessEqual(button.winfo_rootx() + button.winfo_width(),
                                 self.root.winfo_rootx() + self.root.winfo_width())
        # The default action keeps the rightmost position.
        self.assertGreater(app.primary.winfo_rootx(), app.zip_button.winfo_rootx())
        self.assertGreater(app.zip_button.winfo_rootx(), app.again.winfo_rootx())


if __name__ == '__main__':
    unittest.main()
