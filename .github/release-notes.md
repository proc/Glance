## Installing

Download the `.dmg`, open it, and drag Glance into Applications. The `.zip`
holds the same app if you prefer that.

Glance is not signed with an Apple Developer ID, so macOS will refuse to open
it the first time. After trying once, go to **System Settings › Privacy &
Security**, scroll down, and choose **Open Anyway**. Or clear the download flag
in Terminal:

```
xattr -dr com.apple.quarantine /Applications/Glance.app
```

This build is for Apple Silicon Macs running macOS 11 or later.
