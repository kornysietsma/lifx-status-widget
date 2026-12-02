This is the broad start of an idea for further refinement.

I have a single LIFX smart light bulb in my house which I use for displaying my work status (as it sits outside my office)

I currently control it via simple scripts like `/Users/korny/laptop-config/liberis-2024/bin/status_meeting_orange.sh` - using curl and the official LIFX API

However I would prefer something that talks to the light directly, and I gather that the LIFX LAN protocol has been shared and there are libraries like https://github.com/mclarkk/lifxlan (for Python) that allow direct control - this should be faster and doesn't rely on LIFX maintaining their servers!

In terms of interface - I'd like this to be a MacOS app with a toolbar widget to show current light status, and a drop-down menu to pick from a small number of standard colours. I have a project for MPD that I wrote, in the directory /Users/korny/Dropbox/prj/dev/2026/rust-mpd-controller which I hope we can use to avoid a lot of rework - it already handles showing widgets and installation scripts.

We might need to do some research first to see how the lifx lan protocol works, and to find the best rust library to use - I think there are a few out there. 

This is a **personal** project for fun - it doesn't need rigorous testing or complex packaging, I'll install it for me, I'll share the code so others might get ideas, but the target audience is just me, so keep it simple.
