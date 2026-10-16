#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Archive exact full firmware UI inputs before any compiler invocation."""
import gzip
import hashlib
import json
import os
from pathlib import Path
import tarfile
import sys

sys.dont_write_bytecode = True


def digest(path):
    value = hashlib.sha256()
    with path.open('rb') as stream:
        for block in iter(lambda: stream.read(65536), b''):
            value.update(block)
    return value.hexdigest()


def main():
    source = Path(os.environ['DISC_UI_SOURCE'])
    if source.parent != Path('/native') or not source.name.startswith('ui-'):
        raise ValueError('invalid_ui_source_path')
    paths = []
    for path in sorted(source.rglob('*')):
        relative = path.relative_to(source)
        if any(part in {'.git', '__pycache__'} for part in relative.parts):
            continue
        if path.is_symlink():
            raise ValueError('unresolved_source_symlink')
        if not path.is_file():
            continue
        if path.suffix in {'.o', '.d', '.pyc'} or path.name.startswith('mq_ui'):
            raise ValueError('compiled_input_present')
        paths.append(path)
    required = {'Makefile', 'COPYING', 'lvgl/LICENCE.txt', 'lv_conf.h', 'main.c',
                'sqlite3.c', 'apps.c', 'spotify.c', 'spotify_catalog.c',
                'catalog_ipc.c', 'catalog_ipc.h', 'spotify_paths.h',
                'qualification-inputs/build-resident-firmware-ui.sh',
                'qualification-inputs/apps-font.patch',
                'qualification-inputs/catalog-font.patch',
                'qualification-inputs/archive-ui-source.py',
                'qualification-inputs/build-resident-session-recovery-ui.sh',
                'qualification-inputs/recovery-ui-fixtures.c',
                'qualification-inputs/headless-ui.mk',
                'qualification-inputs/parent-playback-headless.c',
                'qualification-inputs/recovery-source-inputs.json',
                'qualification-inputs/build-resident-catalog-paging-controls-ui.sh',
                'qualification-inputs/controls-ui-fixtures.c',
                'qualification-inputs/controls-headless-ui.mk',
                'qualification-inputs/archive-catalog-paging-controls-ui-source.py',
                'qualification-inputs/controls-source-inputs.json'}
    if not required <= {str(path.relative_to(source)) for path in paths}:
        raise ValueError('missing_build_source')
    records = []
    target = Path('/out/ui-source.tar.gz')
    with target.open('wb') as raw:
        with gzip.GzipFile(filename='', mode='wb', fileobj=raw, mtime=0) as compressed:
            with tarfile.open(fileobj=compressed, mode='w') as archive:
                for path in paths:
                    relative = str(path.relative_to(source))
                    info = archive.gettarinfo(str(path), arcname=relative)
                    info.uid = info.gid = info.mtime = 0
                    info.uname = info.gname = ''
                    with path.open('rb') as stream:
                        archive.addfile(info, stream)
                    records.append({'path': relative, 'bytes': path.stat().st_size,
                                    'sha256': digest(path)})
    value = {'status': 'ARCHIVED_EXACT_UI_BUILD_INPUTS', 'source_files': records,
             'source_archive_sha256': digest(target), 'full_production_ui_target': 'mq_ui',
             'resident_wire_version': 7, 'catalog_paging_ui_source_only': True, 'queued_selection_controls_source_only': True,
             'recovery_ui_preserved': True, 'bounded_visible_rows': 5,
             'production_service_ready': False,
             'stock_firmware_source_included': False, 'hardware_actions': 0}
    Path('/out/ui-source.json').write_text(json.dumps(value, indent=2) + '\n')


if __name__ == '__main__':
    main()
