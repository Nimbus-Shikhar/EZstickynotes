/* Anchor translation unit for the header-only CEZstickynotes target.
 *
 * SwiftPM wants at least one compilable source in a C target; this file also
 * #includes the FFI header so a signature mismatch fails the build here,
 * at the C layer, instead of puzzlingly at the Swift layer.
 */
#include "include/ezstickynotes.h"
