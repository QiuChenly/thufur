use objc2_foundation::{NSFileManager, NSString, NSURL};
use std::path::Path;

pub(super) fn trash(path: &Path) -> Result<(), String> {
    let path = path.to_str().ok_or("The path is not valid UTF-8.")?;
    let url = NSURL::fileURLWithPath(&NSString::from_str(path));
    NSFileManager::defaultManager()
        .trashItemAtURL_resultingItemURL_error(&url, None)
        .map_err(|error| error.localizedDescription().to_string())
}
