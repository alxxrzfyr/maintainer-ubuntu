"""The release feature graph must include the bundled SQLite library."""
from pathlib import Path
import subprocess
import unittest


class BundledSqlite(unittest.TestCase):
    def test_release_enables_bundled_sqlite(self):
        root = Path(__file__).resolve().parents[2]
        features = subprocess.check_output([
            'cargo', 'tree', '--locked', '--all-features', '--edges', 'features',
            '-p', 'maintainer-core'], cwd=root, text=True)
        self.assertIn('libsqlite3-sys feature "bundled"', features)
