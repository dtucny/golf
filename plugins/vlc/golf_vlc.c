/* GOLF overlays in VLC 3.
 *
 * Two modules in one plugin:
 *
 *  - a demuxer that recognises a .gol file and offers one subtitle track for
 *    each language the document has;
 *  - a subtitle decoder that draws the document over the video, a frame at
 *    a time, at the size VLC composites subtitles at.
 *
 * The document is not sent down the track. A track carries the file's path,
 * and its packets are only ticks: each one tells the decoder what media time
 * it is at the packet's timestamp, so the overlay stays in step through seeks and changes of speed.
 * Between ticks the decoder works the media time out from the display time
 * VLC asks for and the playback rate.
 *
 * The renderer is the Rust reference renderer, through golf.h.
 */

#define MODULE_STRING "golf"
#define N_(text) (text)

#include <stdlib.h>
#include <string.h>

#ifdef _WIN32
/* VLC 3's headers use poll() and leave it to the build to supply one. */
# include <winsock2.h>
# define poll(fds, count, timeout) WSAPoll(fds, count, timeout)
#endif

#include <vlc_common.h>
#include <vlc_plugin.h>
#include <vlc_codec.h>
#include <vlc_demux.h>
#include <vlc_input.h>
#include <vlc_stream.h>
#include <vlc_subpicture.h>

#include "golf.h"

#define GOLF_CODEC VLC_FOURCC('G', 'O', 'L', 'F')
/* How often the demuxer tells the decoder the time. */
#define TICK (CLOCK_FREQ / 4)

static int OpenDemux(vlc_object_t *);
static void CloseDemux(vlc_object_t *);
static int OpenDecoder(vlc_object_t *);
static void CloseDecoder(vlc_object_t *);

vlc_module_begin()
    set_shortname("GOLF")
    set_description(N_("GOLF graphics overlay decoder"))
    set_category(CAT_INPUT)
    set_subcategory(SUBCAT_INPUT_SCODEC)
    set_capability("spu decoder", 60)
    set_callbacks(OpenDecoder, CloseDecoder)
    /* VLC 3 shows each frame FFmpeg decodes one frame's time early: with no
     * lead the overlay, like VLC's own subtitles, lands a frame behind. */
    add_integer("golf-lead", 1, N_("Frames to draw ahead"),
                N_("Draws the overlay for the frame this many video frames "
                   "after the one VLC asks for. The default of 1 suits video "
                   "decoded by FFmpeg, which is nearly all of it."),
                true)
    add_submodule()
        set_description(N_("GOLF graphics overlay demuxer"))
        set_category(CAT_INPUT)
        set_subcategory(SUBCAT_INPUT_DEMUX)
        /* VLC opens a file added as subtitles with the demuxer named
         * "subtitle" and nothing else, so answer to that name too, ahead of
         * the text subtitle demuxer, and decline what is not GOLF. */
        set_capability("demux", 12)
        set_callbacks(OpenDemux, CloseDemux)
        add_shortcut("golf", "subtitle")
vlc_module_end()

/* The demuxer. */

struct demux_sys_t
{
    es_out_id_t **tracks;
    size_t count;
    /* Media times, from zero. */
    vlc_tick_t next_demux;
    vlc_tick_t next_tick;
    bool slave;
};

static int Demux(demux_t *demux)
{
    demux_sys_t *sys = demux->p_sys;
    const vlc_tick_t barrier = sys->next_demux;

    /* After a jump, start from where the player now is. */
    if (sys->next_tick > barrier + TICK || sys->next_tick < barrier - 2 * TICK)
        sys->next_tick = barrier - barrier % TICK;

    while (sys->next_tick <= barrier)
    {
        for (size_t i = 0; i < sys->count; i++)
        {
            /* The media time goes in the packet too: VLC may restamp a
             * packet on its way to the decoder, as it does when streaming. */
            const int64_t media = sys->next_tick;
            block_t *block = block_Alloc(sizeof(media));
            if (block == NULL)
                continue;
            memcpy(block->p_buffer, &media, sizeof(media));
            block->i_pts = block->i_dts = VLC_TS_0 + sys->next_tick;
            block->i_length = TICK;
            es_out_Send(demux->out, sys->tracks[i], block);
        }
        sys->next_tick += TICK;
    }

    if (!sys->slave)
    {
        es_out_SetPCR(demux->out, VLC_TS_0 + barrier);
        sys->next_demux += CLOCK_FREQ / 8;
    }
    return VLC_DEMUXER_SUCCESS;
}

static int ControlDemux(demux_t *demux, int query, va_list args)
{
    demux_sys_t *sys = demux->p_sys;

    switch (query)
    {
        case DEMUX_CAN_SEEK:
            *va_arg(args, bool *) = true;
            return VLC_SUCCESS;
        case DEMUX_GET_LENGTH:
            /* An overlay lasts as long as the video it is played over. */
            *va_arg(args, int64_t *) = 0;
            return VLC_SUCCESS;
        case DEMUX_GET_TIME:
            *va_arg(args, int64_t *) = sys->next_demux;
            return VLC_SUCCESS;
        case DEMUX_SET_TIME:
            sys->next_demux = va_arg(args, int64_t);
            sys->next_tick = sys->next_demux - sys->next_demux % TICK;
            return VLC_SUCCESS;
        case DEMUX_SET_NEXT_DEMUX_TIME:
            sys->slave = true;
            sys->next_demux = va_arg(args, int64_t) - VLC_TS_0;
            return VLC_SUCCESS;
        default:
            return VLC_EGENERIC;
    }
}

static int OpenDemux(vlc_object_t *object)
{
    demux_t *demux = (demux_t *)object;

    /* A GOLF document names its namespace near the top. */
    const uint8_t *peek;
    ssize_t peeked = vlc_stream_Peek(demux->s, &peek, 2048);
    if (peeked < 16)
        return VLC_EGENERIC;
    static const char mark[] = "urn:x-golf:";
    bool found = false;
    for (ssize_t i = 0; i + (ssize_t)sizeof(mark) - 1 <= peeked && !found; i++)
        found = memcmp(peek + i, mark, sizeof(mark) - 1) == 0;
    if (!found)
        return VLC_EGENERIC;

    if (demux->psz_file == NULL)
    {
        msg_Err(demux, "a GOLF overlay must be a file on this computer");
        return VLC_EGENERIC;
    }

    /* Read it once here, for its languages and to report what is wrong
     * with it. Each track's decoder reads it again for itself. */
    golf_overlay *overlay = golf_overlay_open(demux->psz_file);
    if (golf_overlay_error(overlay) != NULL)
    {
        msg_Err(demux, "%s", golf_overlay_error(overlay));
        golf_overlay_free(overlay);
        return VLC_EGENERIC;
    }

    demux_sys_t *sys = calloc(1, sizeof(*sys));
    size_t languages = golf_overlay_languages(overlay);
    size_t count = languages > 0 ? languages : 1;
    if (sys != NULL)
        sys->tracks = calloc(count, sizeof(*sys->tracks));
    if (sys == NULL || sys->tracks == NULL)
    {
        free(sys);
        golf_overlay_free(overlay);
        return VLC_ENOMEM;
    }

    for (size_t i = 0; i < count; i++)
    {
        es_format_t fmt;
        es_format_Init(&fmt, SPU_ES, GOLF_CODEC);
        const char *lang = golf_overlay_language(overlay, i);
        if (lang != NULL)
            fmt.psz_language = strdup(lang);
        fmt.psz_description = strdup("GOLF overlay");
        /* The first track is the document's own language. */
        fmt.i_priority = i == 0 ? ES_PRIORITY_SELECTABLE_MIN + 1 : ES_PRIORITY_SELECTABLE_MIN;
        fmt.p_extra = strdup(demux->psz_file);
        fmt.i_extra = fmt.p_extra != NULL ? (int)strlen(demux->psz_file) + 1 : 0;
        es_out_id_t *track = es_out_Add(demux->out, &fmt);
        es_format_Clean(&fmt);
        if (track != NULL)
            sys->tracks[sys->count++] = track;
    }
    golf_overlay_free(overlay);

    demux->p_sys = sys;
    demux->pf_demux = Demux;
    demux->pf_control = ControlDemux;
    return VLC_SUCCESS;
}

static void CloseDemux(vlc_object_t *object)
{
    demux_t *demux = (demux_t *)object;
    demux_sys_t *sys = demux->p_sys;
    free(sys->tracks);
    free(sys);
}

/* The decoder. Its state is shared with the pictures it hands to VLC, which
 * can outlive it, so it is counted and locked. */

struct decoder_sys_t
{
    vlc_mutex_t lock;
    int references;
    golf_overlay *overlay;
    char *lang;
    /* The golf-lead option. */
    int lead;
    /* The size the overlay is prepared for, or zero. */
    unsigned width, height;
    /* Set when drawing failed; the decoder reports why at the next tick,
     * since a picture has nowhere to log to. */
    bool broken, reported;
    /* Set until the first tick, and again after each seek. */
    bool fresh;
    /* Counts the frames drawn, so that each picture knows whether it holds
     * the latest. */
    unsigned long drawn;
};

struct subpicture_updater_sys_t
{
    decoder_sys_t *decoder;
    /* The tick's media time, in microseconds from the start, and the rate
     * then: 1000 is normal speed, 500 twice as fast. */
    int64_t media;
    int rate;
    unsigned long holds;
    bool filled;
};

static void Release(decoder_sys_t *sys)
{
    vlc_mutex_lock(&sys->lock);
    int left = --sys->references;
    vlc_mutex_unlock(&sys->lock);
    if (left > 0)
        return;
    golf_overlay_free(sys->overlay);
    vlc_mutex_destroy(&sys->lock);
    free(sys->lang);
    free(sys);
}

/* Draws the frame for a display time if it is not the one this picture
 * already holds. VLC_SUCCESS keeps the picture as it is; anything else has
 * VLC empty it and call Fill, with the lock still held. */
static int Validate(subpicture_t *subpic,
                    bool src_changed, const video_format_t *src,
                    bool dst_changed, const video_format_t *dst,
                    vlc_tick_t date)
{
    VLC_UNUSED(src_changed); VLC_UNUSED(dst_changed);
    subpicture_updater_sys_t *updater = subpic->updater.p_sys;
    decoder_sys_t *sys = updater->decoder;

    vlc_mutex_lock(&sys->lock);
    if (sys->broken)
        goto keep;

    const unsigned width = dst->i_visible_width, height = dst->i_visible_height;
    if (width == 0 || height == 0)
        goto keep;
    if (width != sys->width || height != sys->height)
    {
        if (!golf_overlay_prepare(sys->overlay, width, height, sys->lang))
        {
            sys->broken = true;
            goto keep;
        }
        sys->width = width;
        sys->height = height;
        sys->drawn++;
    }

    /* Media time: the tick's, plus the display time since, at the rate the
     * video is playing. Then half a video frame on: a frame's time is its
     * start, give or take the rounding of the file's timestamps, and the
     * middle of the frame is safely inside it. */
    vlc_tick_t since = (date - subpic->i_start) * 1000 / updater->rate;
    vlc_tick_t media = updater->media + since;
    if (src->i_frame_rate > 0 && src->i_frame_rate_base > 0)
    {
        const vlc_tick_t frame = CLOCK_FREQ * src->i_frame_rate_base / src->i_frame_rate;
        media += frame / 2 + frame * sys->lead;
    }
    else
        media += 500;
    if (media < 0)
        media = 0;
    switch (golf_overlay_render(sys->overlay, media, CLOCK_FREQ))
    {
        case 1:
            sys->drawn++;
            break;
        case 2:
            break;
        default:
            sys->broken = true;
            goto keep;
    }
    if (updater->filled && updater->holds == sys->drawn)
        goto keep;
    return VLC_EGENERIC;

keep:
    vlc_mutex_unlock(&sys->lock);
    return VLC_SUCCESS;
}

/* Copies the part of the frame with anything in it into the picture. */
static void Fill(subpicture_t *subpic,
                 const video_format_t *src, const video_format_t *dst,
                 vlc_tick_t date)
{
    VLC_UNUSED(src); VLC_UNUSED(dst); VLC_UNUSED(date);
    subpicture_updater_sys_t *updater = subpic->updater.p_sys;
    decoder_sys_t *sys = updater->decoder;

    updater->filled = true;
    updater->holds = sys->drawn;
    subpic->i_original_picture_width = sys->width;
    subpic->i_original_picture_height = sys->height;

    uint32_t box[4];
    golf_overlay_dirty(sys->overlay, box);
    const uint8_t *pixels = golf_overlay_pixels(sys->overlay);
    if (pixels != NULL && box[0] < box[2] && box[1] < box[3])
    {
        video_format_t fmt;
        video_format_Init(&fmt, VLC_CODEC_RGBA);
        fmt.i_width = fmt.i_visible_width = box[2] - box[0];
        fmt.i_height = fmt.i_visible_height = box[3] - box[1];
        fmt.i_sar_num = fmt.i_sar_den = 1;
        subpicture_region_t *region = subpicture_region_New(&fmt);
        video_format_Clean(&fmt);
        if (region != NULL)
        {
            region->i_x = (int)box[0];
            region->i_y = (int)box[1];
            region->i_align = SUBPICTURE_ALIGN_TOP | SUBPICTURE_ALIGN_LEFT;
            const plane_t *plane = &region->p_picture->p[0];
            const size_t row = (size_t)(box[2] - box[0]) * 4;
            for (uint32_t y = box[1]; y < box[3]; y++)
                memcpy(plane->p_pixels + (size_t)(y - box[1]) * plane->i_pitch,
                       pixels + ((size_t)y * sys->width + box[0]) * 4, row);
            subpic->p_region = region;
        }
    }
    vlc_mutex_unlock(&sys->lock);
}

static void Destroy(subpicture_t *subpic)
{
    subpicture_updater_sys_t *updater = subpic->updater.p_sys;
    Release(updater->decoder);
    free(updater);
}

/* Each tick becomes a picture that lasts until the next one. */
static int Decode(decoder_t *dec, block_t *block)
{
    decoder_sys_t *sys = dec->p_sys;

    if (block == NULL)
        return VLCDEC_SUCCESS;
    if ((block->i_flags & BLOCK_FLAG_CORRUPTED) || block->i_pts <= VLC_TS_INVALID
     || block->i_buffer != sizeof(int64_t))
    {
        block_Release(block);
        return VLCDEC_SUCCESS;
    }

    vlc_mutex_lock(&sys->lock);
    if (sys->broken && !sys->reported)
    {
        const char *why = golf_overlay_error(sys->overlay);
        msg_Err(dec, "%s", why != NULL ? why : "the overlay could not be drawn");
        sys->reported = true;
    }
    vlc_mutex_unlock(&sys->lock);

    subpicture_updater_sys_t *updater = calloc(1, sizeof(*updater));
    if (updater == NULL)
    {
        block_Release(block);
        return VLCDEC_SUCCESS;
    }
    updater->decoder = sys;
    memcpy(&updater->media, block->p_buffer, sizeof(updater->media));
    updater->rate = decoder_GetDisplayRate(dec);
    if (updater->rate <= 0)
        updater->rate = 1000;

    subpicture_updater_t callbacks = {
        .pf_validate = Validate,
        .pf_update = Fill,
        .pf_destroy = Destroy,
        .p_sys = updater,
    };
    subpicture_t *subpic = decoder_NewSubpicture(dec, &callbacks);
    if (subpic == NULL)
    {
        free(updater);
        block_Release(block);
        return VLCDEC_SUCCESS;
    }
    vlc_mutex_lock(&sys->lock);
    sys->references++;
    vlc_mutex_unlock(&sys->lock);

    /* Ticks arrive ahead of the picture, by as much as VLC buffers. The
     * first one after the track is chosen or the player seeks also covers
     * the frames shown before its time comes. */
    vlc_tick_t back = 0;
    vlc_mutex_lock(&sys->lock);
    if (sys->fresh)
        back = 2 * CLOCK_FREQ;
    sys->fresh = false;
    vlc_mutex_unlock(&sys->lock);
    if (back > block->i_pts - VLC_TS_0)
        back = block->i_pts - VLC_TS_0;
    updater->media -= back * 1000 / updater->rate;

    subpic->i_start = block->i_pts - back;
    subpic->i_stop = block->i_pts + 10 * CLOCK_FREQ;
    subpic->b_ephemer = true;
    subpic->b_absolute = true;
    block_Release(block);
    decoder_QueueSub(dec, subpic);
    return VLCDEC_SUCCESS;
}

static void Flush(decoder_t *dec)
{
    decoder_sys_t *sys = dec->p_sys;
    vlc_mutex_lock(&sys->lock);
    sys->fresh = true;
    vlc_mutex_unlock(&sys->lock);
}

static int OpenDecoder(vlc_object_t *object)
{
    decoder_t *dec = (decoder_t *)object;

    if (dec->fmt_in.i_codec != GOLF_CODEC)
        return VLC_EGENERIC;
    const char *path = dec->fmt_in.p_extra;
    if (path == NULL || dec->fmt_in.i_extra <= 0 || path[dec->fmt_in.i_extra - 1] != '\0')
        return VLC_EGENERIC;

    decoder_sys_t *sys = calloc(1, sizeof(*sys));
    if (sys == NULL)
        return VLC_ENOMEM;
    sys->overlay = golf_overlay_open(path);
    if (golf_overlay_error(sys->overlay) != NULL)
    {
        msg_Err(dec, "%s", golf_overlay_error(sys->overlay));
        golf_overlay_free(sys->overlay);
        free(sys);
        return VLC_EGENERIC;
    }
    if (dec->fmt_in.psz_language != NULL)
        sys->lang = strdup(dec->fmt_in.psz_language);
    sys->lead = (int)var_InheritInteger(dec, "golf-lead");
    vlc_mutex_init(&sys->lock);
    sys->references = 1;
    sys->fresh = true;

    dec->p_sys = sys;
    dec->pf_decode = Decode;
    dec->pf_flush = Flush;
    dec->fmt_out.i_codec = VLC_CODEC_RGBA;
    return VLC_SUCCESS;
}

static void CloseDecoder(vlc_object_t *object)
{
    decoder_t *dec = (decoder_t *)object;
    Release(dec->p_sys);
}
