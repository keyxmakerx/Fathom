# Test photos

`apple-iphone-5-gps.jpg` is a real photo from an Apple iPhone 5 that carries a GPS position (its
Exif GPS section gives latitude 47° 37' 37.8" N, longitude 122° 20' 14.4" W, per the corpus's own
text dump). It is used only to check that the server keeps no location.

What is in it: a close-up of purple flowers outdoors. No person, no text and no name is in the
picture, and its Exif holds only camera make and model (Apple, iPhone 5), software version, times,
exposure settings, the GPS block and a thumbnail (no artist, owner, copyright or comment field).
Checked by looking at the picture and reading the text dump, 22 December 2026.

- Source: `jpg/Apple iPhone 5.jpg` in https://github.com/drewnoakes/metadata-extractor-images
  (branch `main`), downloaded 22 December 2026. The text dump beside it,
  `jpg/metadata/java/Apple iPhone 5.jpg.txt`, lists the tags.
- Terms: that repository's README says "You are free to use these media files however you
  wish." (read 22 December 2026).
- Not altered. It is a test input, not part of the product, and is not served or shipped.

An earlier version of this pull request committed a different sample from the same folder
(`Apple iPhone 4.jpg`); its picture shows a restaurant bill with an operator's name on it, so it was
replaced. Other phone photos from the same folder (iPhone 4S, 6 and HTC One M8) were cleaned
locally only and never committed.
