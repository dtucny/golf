/* A C interface to the GOLF reference renderer, for player plugins.
 *
 * An overlay is one .gol document read from a file, with the fonts and
 * images it names read from the same folder. Prepare it for an output size
 * and a language, then render the frame for each presentation time.
 *
 * An overlay is not safe to use from two threads at once: guard it with a
 * lock if a player calls from more than one.
 */
#ifndef GOLF_H
#define GOLF_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct golf_overlay golf_overlay;

/* Reads a document. `path` is UTF-8. Always returns an overlay, to free
 * with golf_overlay_free; if the file could not be read or has errors,
 * golf_overlay_error says why and nothing else will work. */
golf_overlay *golf_overlay_open(const char *path);
void golf_overlay_free(golf_overlay *overlay);

/* Why the last call failed, or NULL if it did not. Valid until the next
 * call on the overlay. */
const char *golf_overlay_error(const golf_overlay *overlay);

/* The document's languages: its own first, then each one it has a string
 * table for. golf_overlay_language returns NULL past the end. */
size_t golf_overlay_languages(const golf_overlay *overlay);
const char *golf_overlay_language(const golf_overlay *overlay, size_t index);

/* Prepares to draw at an output size, in a language (NULL or "" for the
 * document's own). Returns 1, or 0 on failure. */
int golf_overlay_prepare(golf_overlay *overlay, uint32_t width, uint32_t height, const char *lang);

/* Draws the frame at a presentation time of num / den seconds. Returns 1
 * when the picture changed, 2 when it is the same as the last frame drawn
 * (nothing was drawn), and 0 on failure. */
int golf_overlay_render(golf_overlay *overlay, int64_t num, int64_t den);

/* The last frame drawn: width * height * 4 bytes of red, green, blue and
 * alpha, with the colours not multiplied by the alpha. NULL before the
 * first frame. Valid until the next render or prepare. */
const uint8_t *golf_overlay_pixels(const golf_overlay *overlay);

/* The rectangle of the last frame that has anything in it: x0, y0, x1, y1,
 * all zero when the frame is empty. */
void golf_overlay_dirty(const golf_overlay *overlay, uint32_t rectangle[4]);

#ifdef __cplusplus
}
#endif

#endif
