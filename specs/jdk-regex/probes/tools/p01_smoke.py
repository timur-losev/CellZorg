# SPDX-License-Identifier: AGPL-3.0-only
# Method: original; black-box probes (specs/jdk-regex). No JDK source consulted.
import os, sys; sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from pl import table
table("p01_smoke", [
 ("/a(b)?/", "xab a"),
 ("/(a+)+b/", "aaaaaaaaaaaaaaaaaaaa"),
 ("/x*/", "axxb"),
])
