"""Rebuilds the KDBX fixtures of the Rust tests from the converter's test XML
(made-up data, password "test"):

  crates/core/tests/fixtures/sic2kdbx.kdbx   converted by the current sic2kdbx,
                                           then given a light key derivation
  crates/core/tests/fixtures/unordered.kdbx  the same without canonical_order(),
                                           as older sic2kdbx versions wrote it,
                                           with the converter's key derivation

Run from this folder: .venv\\Scripts\\python make_fixtures.py
"""

import os
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.dirname(os.path.dirname(HERE))
sys.path[:0] = [HERE, os.path.join(HERE, "tests")]

from pykeepass import PyKeePass  # noqa: E402

import sic2kdbx  # noqa: E402
import test_sic2kdbx  # noqa: E402

FIXTURES = os.path.join(REPO, "crates", "core", "tests", "fixtures")


def build(name):
    with tempfile.TemporaryDirectory() as tmp:
        xml = os.path.join(tmp, "export.xml")
        with open(xml, "w", encoding="utf-8") as f:
            f.write(test_sic2kdbx.XML)
        out = os.path.join(FIXTURES, name)
        if os.path.exists(out):
            os.remove(out)
        sic2kdbx.convert(sic2kdbx.parse_sic(xml), out, "test")


def lighten(name):
    """Makes Argon2 cheap (1 MiB, 2 iterations). Most tests open and save
    sic2kdbx.kdbx, some many times, and the converter's 64 MiB took most of
    their time."""
    kp = PyKeePass(os.path.join(FIXTURES, name), password="test")
    parameters = kp.kdbx.header.value.dynamic_header.kdf_parameters.data.dict
    parameters["M"].value = 1 << 20
    parameters["I"].value = 2
    kp.save()


build("sic2kdbx.kdbx")
lighten("sic2kdbx.kdbx")
sic2kdbx.canonical_order = lambda kp: None
build("unordered.kdbx")
