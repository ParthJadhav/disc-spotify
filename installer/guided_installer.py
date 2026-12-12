"""Small Tk front-end; the upstream CLI still owns every destructive operation."""
from contextlib import redirect_stderr, redirect_stdout
import io
import os
from pathlib import Path
import queue
import re
import sys
import threading
import time

from release_layout import release_root

# A windowed PyInstaller process has no standard streams. Upstream ui.py reads
# stdout.isatty() at import time, before our per-run progress adapter is installed.
if sys.stdout is None:
    sys.stdout = io.StringIO()
if sys.stderr is None:
    sys.stderr = io.StringIO()
if getattr(sys, 'frozen', False) and sys.platform == 'darwin':
    # Use macOS's CA bundle, never the build machine's Python install path.
    os.environ.setdefault('SSL_CERT_FILE', '/etc/ssl/cert.pem')



def _bundle_development_env():
    """A double-clicked app has no shell to export DISC_DEV_SSH. A development bundle (packaged only with the explicit
    dev opt-in and named -devkey/-devssh) says so in its pinned manifest; mirror that into the environment before
    disc_installer and the recipe read it at import. Release bundles carry neither flag, so nothing changes for them."""
    import json
    root = release_root()
    try:
        pin = root / 'component-manifest.json'
        if pin.is_symlink() or not pin.is_file():
            return
        manifest = json.loads(pin.read_text())
    except (OSError, ValueError, RecursionError):
        return
    if not isinstance(manifest, dict):
        return
    if manifest.get('development_ssh_at_boot'):
        os.environ['DISC_DEV_SSH'] = '1'
    if manifest.get('development_update_key'):
        os.environ['DISC_DEV_KEY'] = '1'


_bundle_development_env()
import disc_installer as cli
from product import DISCLAIMER, PRODUCT_NAME
from diskos_installer import platform_probe, ui
from diskos_installer.errors import WAIT_THEN_RECOVER
from diskos_installer.reporter import QueueReporter

BUILD_STOPPED = 'Image verification failed. Nothing was written to the DISC.'


def failure_summary(message):
    """Keep the recovery log visible even for long or multiline diagnostics."""
    if message.startswith(BUILD_STOPPED):
        return '[E232] ' + BUILD_STOPPED + ' See details below.'
    if len(message) <= 150 and message.count('\n') < 2:
        return message
    code = re.match(r'\[[EF]\d{3}\] ', message)
    prefix = code[0] if code else ''
    if WAIT_THEN_RECOVER in message:
        return prefix + ('Keep the DISC powered and connected for at least 25 minutes. '
                         'Follow the recovery instructions in the details below.')
    return prefix + 'Installer stopped. Read the details below before taking further action.'


class Transcript(io.StringIO):
    """Bounded terminal output, including the upstream confirmation summary."""
    def __init__(self, events):
        super().__init__()
        self.events = events

    def write(self, text):
        self.events.put(('log', {'line': text}))
        if self.tell() > 16384:
            tail = self.getvalue()[-8192:]
            self.seek(0)
            self.truncate()
            super().write(tail)
        return super().write(text)


class DiskOSBackend:
    def __init__(self, report=print):
        self.report = report

    def obtain(self, command, path, download, cancelled, publish_lock):
        cli.require_flash_host()
        if path is None and not download:
            raise ValueError('Choose a FiiO V2.57 zip or Download from FiiO.')
        cli.check_portable_tools()
        if command == 'install':
            cli.check_install_components()
        return cli.obtain_firmware(path, download, Path.home() / '.disc-spotify/firmware',
                                   cancelled, publish_lock, self.report)

    def count(self):
        # Upstream filters a108:eaef; no other hardware inventory is requested.
        return platform_probe.maskrom_count()

    def run(self, command, firmware, events, confirm):
        from diskos_installer import __main__ as upstream
        transcript = Transcript(events)
        original_confirm, original_error = ui.confirm, ui.err
        original_reporter = upstream.CLIReporter
        failure = None
        prompted = False

        def report_error(message):
            # diskOS renders its coded exception here, then returns an exit code.
            # Keep the full recovery action in the terminal state as well as the log.
            nonlocal failure
            failure = str(message)
            original_error(message)

        def dialog(prompt, default=False):
            # This IS ui.confirm's GUI implementation, not an auto-yes. Keep the
            # CLI's complete summary and invoke a fresh modal for every prompt.
            nonlocal prompted
            prompted = True
            return confirm(transcript.getvalue()[-8192:] + '\n' + prompt)

        try:
            ui.confirm, ui.err = dialog, report_error
            upstream.CLIReporter = lambda: QueueReporter(events)
            with redirect_stdout(transcript), redirect_stderr(transcript):
                result = cli.run_diskos(command, firmware)
            if result not in (0, 3) and failure:
                if not prompted and failure.startswith('[E232]'):
                    failure = BUILD_STOPPED + '\n' + failure
                raise ValueError(failure)
            return result
        finally:
            ui.confirm, ui.err = original_confirm, original_error
            upstream.CLIReporter = original_reporter


class Controller:
    """One run at a time. Widgets only consume events on Tk's main thread."""
    TERMINAL = {'welcome', 'done', 'cancelled', 'failed'}

    def __init__(self, backend=None):
        self.backend = backend or DiskOSBackend(self._download_status)
        self.events = queue.Queue()
        self.state = 'welcome'
        self.command = 'install'
        self.worker = None
        self.lock = threading.Lock()
        self.cancelled = threading.Event()
        self.answer_ready = threading.Event()
        self.answer = False

    def _download_status(self, message):
        with self.lock:
            if not self.cancelled.is_set():
                self.events.put(('status', {'message': message}))

    def _state(self, state, message):
        self.state = state
        self.events.put(('state', {'state': state, 'message': message}))

    def start(self, command, path=None, download=False):
        with self.lock:
            if self.state not in self.TERMINAL or (self.worker and self.worker.is_alive()):
                raise ValueError('An installation is already active.')
            if command not in {'install', 'restore-stock'}:
                raise ValueError('Unsupported guided operation.')
            self.command = command
            self.cancelled.clear()
            self._state('preparing', 'Checking / downloading the official FiiO V2.57 zip…')
            self.worker = threading.Thread(target=self._run, args=(path, download), daemon=False)
            try:
                self.worker.start()
            except RuntimeError as error:
                self._state('failed', f'Could not start the installer. Close other apps and try again. ({error})')

    def _confirm(self, summary):
        with self.lock:
            self.answer = False
            self.answer_ready.clear()
            self._state('confirm', 'Read the upstream summary and confirm before flashing.')
            self.events.put(('confirm', {'summary': summary}))
        self.answer_ready.wait()
        with self.lock:
            accepted = self.answer
            self._state('running', 'Keep connected. Do not close the app or let the Mac sleep.')
            return accepted

    def resolve(self, accepted):
        with self.lock:
            if self.state != 'confirm' or self.answer_ready.is_set():
                return False
            self.answer = accepted is True
            self.answer_ready.set()
            return True

    def cancel(self):
        with self.lock:
            if self.state not in {'preparing', 'waiting'}:
                return False
            self.cancelled.set()
            self._state('cancelling', 'Cancelling… Waiting for the current check or download read to finish.')
            return True

    def _run(self, path, download):
        try:
            firmware = self.backend.obtain(self.command, path, download, self.cancelled, self.lock)
            with self.lock:
                if self.cancelled.is_set():
                    self._state('cancelled', 'Cancelled before starting the device operation.')
                    return
                self._state('waiting', 'Power OFF the DISC. Hold Vol-Down while plugging in USB. '
                            'Waiting for exactly one DISC in flash mode (a108:eaef)…')
            while not self.cancelled.is_set():
                count = self.backend.count()
                if count < 0:
                    raise ValueError('Cannot check flash mode. Reopen the complete app bundle; '
                                     'its bundled libusb may be missing or blocked.')
                if count > 1:
                    raise ValueError('More than one DISC is in flash mode. Connect only one and retry.')
                if count == 1:
                    break
                self.cancelled.wait(1)
            # Serialize cancel vs. entry into the non-cancellable upstream flow.
            with self.lock:
                if self.cancelled.is_set():
                    self._state('cancelled', 'Cancelled before starting the device operation.')
                    return
                self._state('running', 'Building locally, then flashing and verifying (~20 minutes). '
                            'Keep connected; do not let the Mac sleep.')
            result = self.backend.run(self.command, firmware, self.events, self._confirm)
            if result == 0:
                self._state('done', 'Verified. Power-cycle the DISC.' + (
                    f'\nConnect to Wi-Fi, open {PRODUCT_NAME} → Sign in, and enter the code at '
                    'https://spotify.com/pair. Spotify Premium is required.'
                    if self.command == 'install' else '\nStock firmware restored. Saved data is not erased.'))
            elif result == 3:
                self._state('cancelled', 'Cancelled at the upstream confirmation. Nothing flashed.')
            else:
                raise ValueError(f'Installer stopped (exit {result}). Read the details below. '
                                 'Do not retry an uncertain write automatically.')
        except (Exception, SystemExit) as error:
            with self.lock:
                if self.cancelled.is_set():
                    self._state('cancelled', 'Cancelled before starting the device operation.')
                else:
                    self._state('failed', str(error))


class App:
    def __init__(self, root, controller=None):
        import tkinter as tk
        from tkinter import ttk
        from tkinter.scrolledtext import ScrolledText
        self.root, self.controller = root, controller or Controller()
        self.started = None
        root.title(f'{PRODUCT_NAME} Installer')
        root.geometry('760x730')
        root.minsize(740, 660)
        body = ttk.Frame(root, padding=22)
        body.pack(fill='both', expand=True)
        ttk.Label(body, text=f'Install {PRODUCT_NAME}', font=('', 22, 'bold')).pack(anchor='w')
        ttk.Label(body, text=DISCLAIMER, wraplength=690).pack(anchor='w', pady=10)
        ttk.Label(body, wraplength=690, text='Before you begin: charge the DISC, back up personal files, '
                  'and install the COMPLETE official FiiO V2.57 firmware (kernel and recovery). '
                  'Allow several GB of disk space. Your image is built locally; never share it or the FiiO zip. '
                  'This is pre-release software; keep a restore path available.').pack(anchor='w')
        self.command = tk.StringVar(value='install')
        self.inputs = []
        for title, value in [(f'Install {PRODUCT_NAME}', 'install'), ('Restore stock firmware', 'restore-stock')]:
            button = ttk.Radiobutton(body, text=title,
                                     variable=self.command, value=value)
            button.pack(anchor='w', pady=3)
            self.inputs.append(button)
        ttk.Label(body, text='Restore keeps saved files and Spotify credentials. Sign out on the player first '
                  'if you want to remove your saved login.', wraplength=690).pack(anchor='w', pady=5)
        self.path = tk.StringVar()
        entry = ttk.Entry(body, textvariable=self.path)
        entry.pack(fill='x', pady=(10, 4))
        choose = ttk.Button(body, text='Choose your FiiO V2.57 zip…', command=self.choose)
        choose.pack(anchor='w')
        self.download = tk.BooleanVar(value=False)
        download = ttk.Checkbutton(body, text='Download the pinned official V2.57 zip from FiiO instead',
                                   variable=self.download)
        download.pack(anchor='w', pady=8)
        self.inputs += [entry, choose, download]
        self.start_button = ttk.Button(body, text='Continue', command=self.start)
        self.start_button.pack(anchor='w')
        self.inputs.append(self.start_button)
        self.cancel_button = ttk.Button(body, text='Cancel preparation / USB waiting', command=self.controller.cancel)
        self.cancel_button.pack(anchor='w', pady=5)
        self.status = ttk.Label(body, text='Welcome. Choose an operation and your firmware source.', wraplength=690)
        self.status.pack(fill='x', pady=10)
        self.warning = ttk.Label(body, text='Keep the DISC connected throughout flashing and verification (~20 min).',
                                 wraplength=690)
        self.warning.pack(anchor='w')
        self.bar = ttk.Progressbar(body, mode='indeterminate')
        self.bar.pack(fill='x', pady=8)
        self.elapsed = ttk.Label(body)
        self.elapsed.pack(anchor='w')
        self.details = ScrolledText(body, height=8, wrap='word', state='disabled')
        self.details.pack(fill='both', expand=True, pady=6)
        root.protocol('WM_DELETE_WINDOW', self.close)
        root.after(100, self.poll)

    def choose(self):
        from tkinter import filedialog
        path = filedialog.askopenfilename(title='Choose official FiiO V2.57 firmware', filetypes=[('Firmware zip', '*.zip')])
        if path:
            self.path.set(path)
            self.download.set(False)

    def start(self):
        from tkinter import messagebox
        try:
            path = Path(self.path.get()).expanduser() if self.path.get().strip() else None
            if not self.download.get() and path is None:
                raise ValueError('Choose a zip, or select Download from FiiO.')
            self.controller.start(self.command.get(), None if self.download.get() else path, self.download.get())
            self.started = time.monotonic()
        except ValueError as error:
            messagebox.showerror(PRODUCT_NAME, str(error), parent=self.root)

    def log(self, text):
        self.details.configure(state='normal')
        self.details.insert('end', text + '\n')
        # Bounded UI transcript; upstream keeps its own flash evidence in state.
        if int(self.details.index('end-1c').split('.')[0]) > 300:
            self.details.delete('1.0', '100.0')
        self.details.see('end')
        self.details.configure(state='disabled')

    def poll(self):
        from tkinter import messagebox
        for _ in range(100):
            try:
                kind, data = self.controller.events.get_nowait()
            except queue.Empty:
                break
            if kind == 'state':
                message = data['message']
                self.status.configure(text=failure_summary(message) if data['state'] == 'failed' else message)
                self.log(message)
                self.bar.stop()
                if data['state'] not in Controller.TERMINAL:
                    self.bar.configure(mode='indeterminate')
                    self.bar.start()
            elif kind == 'confirm':
                try:
                    answer = messagebox.askokcancel('Confirm before flashing', data['summary'],
                                                   default='cancel', icon='warning', parent=self.root)
                except Exception:
                    self.controller.resolve(False)
                    self.log('Could not show confirmation. The operation was declined.')
                else:
                    self.controller.resolve(answer)
            elif kind in {'phase', 'status'}:
                text = data.get('name', data.get('message', ''))
                self.status.configure(text=text)
                self.log(text)
            elif kind == 'progress' and data['total'] > 0:
                self.bar.stop()
                self.bar.configure(mode='determinate', value=100 * data['completed'] / data['total'])
            elif kind == 'indeterminate':
                self.bar.stop()
                if data['active']:
                    self.bar.configure(mode='indeterminate')
                    self.bar.start()
            elif kind in {'log', 'warning', 'error', 'ok'}:
                self.log(data.get('line', data.get('message', '')))
        busy = self.controller.state not in Controller.TERMINAL
        for widget in self.inputs:
            widget.configure(state='disabled' if busy else 'normal')
        self.cancel_button.configure(state='normal' if self.controller.state in {'preparing', 'waiting'} else 'disabled')
        if busy and self.started:
            self.elapsed.configure(text=f'Elapsed: {int(time.monotonic() - self.started)} seconds')
        self.root.after(100, self.poll)

    def close(self):
        from tkinter import messagebox
        if self.controller.state not in Controller.TERMINAL or (
                self.controller.worker and self.controller.worker.is_alive()):
            messagebox.showwarning(PRODUCT_NAME, 'An operation is active. Keep connected. '
                                   'Cancel preparation / USB waiting or decline the flash confirmation, '
                                   'then wait for the operation to stop before closing.', parent=self.root)
            return
        self.root.destroy()


def main():
    import tkinter as tk
    root = tk.Tk()
    app = App(root)
    if sys.argv[1:] == ['--self-check']:
        # Safe frozen-app smoke check: no controller start, USB probe or tools run.
        from diskos_installer.service import require_firmware_dependencies
        require_firmware_dependencies()
        cli.recipe.component_manifest(cli.ROOT)
        for name in ('usbboot', 'mksquashfs', 'unsquashfs', 'my_write6_dram.bin', 'disc_spl_lpddr3.bin'):
            path = cli.recipe.bundle.native(name)
            if not Path(path).is_file() or not cli.recipe.bundle.is_vendored(path):
                raise ValueError('Missing tool: ' + name)
        if platform_probe._bundled_libusb_backend() is None:
            raise ValueError('Bundled libusb cannot load')
        root.update()
        root.destroy()
        return 0
    root.mainloop()
    return 0


if __name__ == '__main__':
    sys.exit(main())
