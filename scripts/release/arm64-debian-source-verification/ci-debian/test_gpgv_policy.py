"""Small offline status/normalization fixtures; native compatibility smoke is separate."""
import io
import types
import unittest
from unittest.mock import patch

import verify_debian_release_gpgv as v


class GpgvPolicy(unittest.TestCase):
    def result(self, statuses=None, data=b"fixture-body\n", code=0):
        if statuses is None:
            statuses=[("VALIDSIG", *args) for args in sorted(v.EXACT_VALID_STATUS)]
        stderr="".join("[GNUPG:] "+" ".join(line)+"\n" for line in statuses).encode()
        return types.SimpleNamespace(returncode=code, stdout=data, stderr=stderr)

    def test_exact_and_normalization(self):
        with patch.multiple(v, GNU_PAYLOAD_BYTES=len(b"fixture-body\n"),
                            GNU_PAYLOAD_SHA256=v.sha(b"fixture-body\n"),
                            VERIFIED_PAYLOAD_BYTES=len(b"fixture-body"),
                            VERIFIED_PAYLOAD_SHA256=v.sha(b"fixture-body")):
            self.assertEqual(v.probe_status(self.result()),"fixture-body")
            for data in (b"fixture-body", b"fixture-body\n\n", b"fixture-bodY\n"):
                with self.assertRaises(ValueError):
                    v.probe_status(self.result(data=data))

    def test_require_every_main_fingerprint_and_exact_signing_tuple(self):
        rows=[("VALIDSIG",*args) for args in sorted(v.EXACT_VALID_STATUS)]
        for i in range(len(rows)):
            with self.assertRaises(ValueError):
                v.probe_status(self.result(rows[:i]+rows[i+1:]))
        with self.assertRaisesRegex(ValueError,"unexpected|Unexpected|unacceptable"):
            changed=rows[0][:3]+("9999999999",)+rows[0][4:]
            v.probe_status(self.result([changed,*rows[1:]]))
        with self.assertRaises(ValueError):
            v.probe_status(self.result(rows+[rows[0]]))

    def test_nonzero_and_unknown_expired_revoked_status(self):
        with self.assertRaises(ValueError):
            v.probe_status(self.result(code=2))
        rows=[("VALIDSIG",*args) for args in sorted(v.EXACT_VALID_STATUS)]
        for kind in ("BADSIG","NO_PUBKEY","EXPKEYSIG","REVKEYSIG","KEYREVOKED"):
            with self.assertRaisesRegex(ValueError,kind):
                v.probe_status(self.result(rows+[(kind,"1")]))

    def test_sha256_portable_stream_ceiling_and_chunks(self):
        class BoundedRead(io.BytesIO):
            def read(self, size=-1):
                assert 0 < size <= 1 << 20
                return super().read(size)
        payload = bytes(range(256)) * 8193
        self.assertEqual(v.sha256_stream(BoundedRead(payload),len(payload)),v.sha(payload))
        self.assertEqual(v.sha256_stream(BoundedRead(b""),0),v.sha(b""))
        with self.assertRaisesRegex(ValueError,"fixed byte ceiling"):
            v.sha256_stream(BoundedRead(payload),len(payload)-1)

    def test_tampered_release_rejected_before_invoking_gpgv(self):
        with patch.object(v.subprocess,"run") as invoke:
            with self.assertRaisesRegex(ValueError,"Wrong Debian InRelease"):
                v.verified_cleartext(b"invalid",v.Path("."),expected_binary_sha256="0"*64)
            invoke.assert_not_called()


if __name__ == "__main__":
    unittest.main()
