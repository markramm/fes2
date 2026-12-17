---
# Author comment preserved across patches
id: tricky-entry
title: "YAML 1.1 & CRLF Fixture"
type: note
flag_yes: "yes" # keep yes comment
flag_no: "no"
flag_on: "on"
flag_off: "off"
code_str: "0123" # leading zero code
version_str: "1.0"
status: draft
tags:
  - compat
---

## Overview

This entry uses UTF-8 BOM and CRLF line endings. ^tricky1

---

## Fenced Divider

```yaml
---
sample: yes
---
```
