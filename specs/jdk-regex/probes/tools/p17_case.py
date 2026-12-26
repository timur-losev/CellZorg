# SPDX-License-Identifier: AGPL-3.0-only
# Method: original; black-box probes (specs/jdk-regex). No JDK source consulted.
import os, sys; sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from pl import members, compile_errors
CAND = [0x3B8, 0x398, 0x3D1, 0x3F4, 0x3F1, 0x3C1, 0x3A1, 0x3C9, 0x3A9, 0x2126, 0x1E9B, 0x1E61, 0x1E60, 0x73, 0x53, 0x17F, 0x1C4, 0x1C5, 0x1C6, 0x69, 0x49, 0x130, 0x131, 0x345, 0x3B9, 0x399, 0x1FBE, 0xE5, 0xC5, 0x212B]
members("p17_case", [("/\\u03b8/iu", CAND), ("/\\u03d1/iu", CAND), ("/\\u03f4/iu", CAND), ("/\\u03c1/iu", CAND), ("/\\u2126/iu", CAND), ("/\\u03c9/iu", CAND), ("/\\u1e9b/iu", CAND), ("/\\u0345/iu", CAND),
  ("/\\u1fbe/iu", CAND), ("/\\u0399/iu", CAND), ("/\\u0130/iu", CAND), ("/\\u0131/iu", CAND), ("/\\u212b/iu", CAND), ("/[\\u03b8]/iu", CAND), ("/[\\u0130]/iu", CAND), ("/[\\u03b8-\\u03b8]/iu", CAND),
  ("/[\\u1e9b]/iu", CAND), ("/[\\u0345]/iu", CAND), ("/\\u03b8/i", CAND), ("/[\\u03b8]/i", CAND)])
compile_errors("p17_qidx", [r"/\Qab\E(/", r"/\Qa(\E)/", r"/\Qab\E[/", r"/\Qabc\E\y/", r"/[\Qa\E/", r"/x\Qab\E*{/"])
