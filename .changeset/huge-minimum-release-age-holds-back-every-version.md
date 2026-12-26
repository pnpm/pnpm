---
"pnpm": patch
---

A `minimumReleaseAge` that reaches back before the year -9999, such as `99999999999` minutes, now holds back every version. pnpm turned the age check off under such an age before, and installed versions published minutes earlier.
