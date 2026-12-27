// The shape of a word, so dust can settle into it. Drawn the way Blood's own text
// is (light hinting, HarfBuzz spacing), or the two wouldn't line up.
#include <math.h>
#include <stdint.h>
#include <stdlib.h>
#include <ft2build.h>
#include FT_FREETYPE_H
#include <hb.h>
#include <hb-ft.h>

// Adds one glyph to `out`, a `w` by `h` map of how covered each pixel is.
static void put(FT_GlyphSlot slot, long x, long y, uint8_t *out, long w, long h) {
    const FT_Bitmap *bm = &slot->bitmap;
    if (bm->pixel_mode != FT_PIXEL_MODE_GRAY || bm->pitch < 0) return;
    for (long r = 0; r < (long)bm->rows; r++) {
        for (long c = 0; c < (long)bm->width; c++) {
            long px = x + slot->bitmap_left + c, py = y - slot->bitmap_top + r;
            if (px < 0 || py < 0 || px >= w || py >= h) continue;
            uint8_t cover = bm->buffer[r * bm->pitch + c];
            if (cover > out[py * w + px]) out[py * w + px] = cover;
        }
    }
}

// `text` starts at `x` in a line `line` tall whose top is at `y`, all in pixels.
// Returns 0 if the font can't be read, and `out` is then left alone.
uint64_t stroopy_letters(const char *font, const uint8_t *text, size_t len, float size,
                        float x, float y, float line, uint8_t *out, size_t out_len, uint64_t w) {
    if (w == 0 || len > 4096 || !isfinite(size) || size <= 0.0f || size > 1000.0f) return 0;
    FT_Library ft = NULL;
    FT_Face face = NULL;
    hb_font_t *hb = NULL;
    hb_buffer_t *buf = NULL;
    uint64_t done = 0;
    if (FT_Init_FreeType(&ft)) return 0;
    if (FT_New_Face(ft, font, 0, &face)) goto end;
    if (FT_Set_Char_Size(face, 0, (FT_F26Dot6)(roundf(size * 4.0f) * 16.0f), 72, 72)) goto end;
    hb = hb_ft_font_create_referenced(face);
    buf = hb_buffer_create();
    if (!hb || !buf) goto end;
    hb_buffer_add_utf8(buf, (const char *)text, (int)len, 0, (int)len);
    hb_buffer_guess_segment_properties(buf);
    hb_shape(hb, buf, NULL, 0);
    unsigned count = 0;
    const hb_glyph_info_t *info = hb_buffer_get_glyph_infos(buf, &count);
    const hb_glyph_position_t *at = hb_buffer_get_glyph_positions(buf, &count);
    float up = (float)face->size->metrics.ascender / 64.0f;
    float down = -(float)face->size->metrics.descender / 64.0f;
    float base = y + (line + up - down) * 0.5f;
    for (unsigned i = 0; i < count; i++) {
        float gx = x + (float)at[i].x_offset / 64.0f, whole = floorf(gx);
        FT_Vector part = { (FT_Pos)(floorf((gx - whole) * 4.0f) * 16.0f), 0 };
        FT_Set_Transform(face, NULL, &part);
        if (!FT_Load_Glyph(face, info[i].codepoint, FT_LOAD_RENDER | FT_LOAD_TARGET_LIGHT))
            put(face->glyph, (long)whole, (long)roundf(base - (float)at[i].y_offset / 64.0f), out, (long)w, (long)(out_len / w));
        x += (float)at[i].x_advance / 64.0f;
    }
    done = 1;
end:
    if (buf) hb_buffer_destroy(buf);
    if (hb) hb_font_destroy(hb);
    if (face) FT_Done_Face(face);
    FT_Done_FreeType(ft);
    return done;
}
