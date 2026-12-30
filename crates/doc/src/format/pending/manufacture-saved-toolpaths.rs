//! The toolpaths made are kept beside the design in the container, as files under the reserved
//! plugin-data id `cam-made` (`plugins/cam-made/index.json` and `plugins/cam-made/blobs/<sha256>`),
//! so that a job opened again has them without making them. Nothing in the design itself says they
//! are there. An older design has none and its toolpaths are made as before. The last release does
//! not know them: it opens the design, and saves the files back as they came; one whose toolpath was
//! changed there is found not to hold when it is opened here, and is made again.
