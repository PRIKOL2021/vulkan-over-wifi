/* Linux lab for libavcodec 61, libavutil 59, libyuv 0 and TurboJPEG.
   The Rust caller validates the size of every BGRA input and output buffer.
   No device discovery or frame queues outside the caller's own V100 session. */
#include <libavcodec/avcodec.h>
#include <libavutil/opt.h>
#include <libavutil/error.h>
#include <stdlib.h>
#include <turbojpeg.h>

extern int ARGBToNV12(const uint8_t*, int, uint8_t*, int, uint8_t*, int, int, int);
extern int NV12ToARGB(const uint8_t*, int, const uint8_t*, int, uint8_t*, int, int, int);
extern int I420ToARGB(const uint8_t*, int, const uint8_t*, int, const uint8_t*, int,
                      uint8_t*, int, int, int);
enum { W = 1280, H = 720 };
typedef struct {
    AVCodecContext *enc, *dec;
    AVFrame *src, *dst;
    AVPacket *pkt;
    tjhandle compress, decompress;
    unsigned char *jpeg;
    unsigned long jpeg_cap, jpeg_size;
    int64_t pts;
    int quality;
} Session;

void video_close(Session *s) {
    if (!s) return;
    avcodec_free_context(&s->enc);
    avcodec_free_context(&s->dec);
    av_frame_free(&s->src);
    av_frame_free(&s->dst);
    av_packet_free(&s->pkt);
    if (s->jpeg) tjFree(s->jpeg);
    if (s->compress) tjDestroy(s->compress);
    if (s->decompress) tjDestroy(s->decompress);
    free(s);
}

#define CHECK(x) do { int rc_ = (x); if (rc_ < 0) { *status = rc_; goto fail; } } while(0)
#define OPT(name, value) CHECK(av_opt_set(s->enc->priv_data, name, value, 0))

/* kind 1 = H.264, 2 = HEVC, 3 = TurboJPEG. NVENC uses the only GPU of the server. */
Session *video_open(int kind, int rate, int preset, int quality, int decode, int *status) {
    *status = AVERROR(EINVAL);
    if (kind < 1 || kind > 3 || (preset != 1 && preset != 4) || rate < 4 || rate > 80 ||
        quality < 30 || quality > 95 || (avcodec_version() >> 16) != 61 ||
        (avutil_version() >> 16) != 59) return NULL;
    Session *s = calloc(1, sizeof(Session));
    if (!s) return NULL;
    if (kind == 3) {
        s->quality = quality;
        s->jpeg_cap = tjBufSize(W,H,TJSAMP_420);
        s->jpeg = tjAlloc((int)s->jpeg_cap);
        s->compress = tjInitCompress();
        if (decode) s->decompress = tjInitDecompress();
        if (!s->jpeg || !s->compress || (decode && !s->decompress)) goto fail;
        *status = 0;
        return s;
    }
    const AVCodec *enc = avcodec_find_encoder_by_name(kind == 1 ? "h264_nvenc" : "hevc_nvenc");
    if (!enc) goto fail;
    s->enc = avcodec_alloc_context3(enc);
    s->src = av_frame_alloc();
    s->pkt = av_packet_alloc();
    if (!s->enc || !s->src || !s->pkt) goto fail;
    s->enc->width = W;
    s->enc->height = H;
    s->enc->pix_fmt = AV_PIX_FMT_NV12;
    s->enc->time_base = (AVRational){1,60};
    s->enc->framerate = (AVRational){60,1};
    s->enc->bit_rate = (int64_t)rate * 1000000;
    s->enc->rc_max_rate = s->enc->bit_rate;
    s->enc->rc_buffer_size = s->enc->bit_rate / 60;
    s->enc->gop_size = 120;
    s->enc->max_b_frames = 0;
    /* Volta does not expose custom reference counts. Keep its preset default. */
    s->enc->color_range = AVCOL_RANGE_MPEG;
    s->enc->colorspace = AVCOL_SPC_SMPTE170M;
    s->enc->flags |= AV_CODEC_FLAG_LOW_DELAY;
    OPT("gpu","0");
    OPT("preset",preset == 1 ? "p1" : "p4");
    OPT("tune","ull");
    OPT("rc","cbr");
    OPT("rc-lookahead","0");
    OPT("zerolatency","1");
    OPT("delay","0");
    OPT("multipass","disabled");
    CHECK(avcodec_open2(s->enc, enc, NULL));
    s->src->format = AV_PIX_FMT_NV12;
    s->src->color_range = s->enc->color_range;
    s->src->colorspace = s->enc->colorspace;
    s->src->width = W;
    s->src->height = H;
    CHECK(av_frame_get_buffer(s->src, 32));
    if (decode) {
        const AVCodec *dec = avcodec_find_decoder(enc->id);
        if (!dec) goto fail;
        s->dec = avcodec_alloc_context3(dec);
        s->dst = av_frame_alloc();
        if (!s->dec || !s->dst) goto fail;
        s->dec->thread_count = 1;
        s->dec->flags |= AV_CODEC_FLAG_LOW_DELAY;
        CHECK(avcodec_open2(s->dec, dec, NULL));
    }
    *status = 0;
    return s;
fail:
    video_close(s);
    return NULL;
}

/* Return exactly one complete frame without sending another picture or flushing. */
int video_encode(Session *s, const uint8_t *bgra, const uint8_t **bytes, int *key) {
    if (s->compress) {
        s->jpeg_size = s->jpeg_cap;
        if (tjCompress2(s->compress, bgra, W, W*4, H, TJPF_BGRA, &s->jpeg, &s->jpeg_size,
                        TJSAMP_420, s->quality, TJFLAG_NOREALLOC|TJFLAG_FASTDCT) < 0) return -1;
        *bytes = s->jpeg;
        *key = 1;
        return (int)s->jpeg_size;
    }
    av_packet_unref(s->pkt);
    AVFrame *f = s->src;
    int rc = av_frame_make_writable(f);
    if (rc < 0) return rc;
    /* libyuv ARGB in little-endian memory is B,G,R,A. Limited-range BT.601. */
    rc = ARGBToNV12(bgra, W*4, f->data[0], f->linesize[0], f->data[1], f->linesize[1], W, H);
    if (rc) return -1;
    f->pts = s->pts++;
    rc = avcodec_send_frame(s->enc, f);
    if (rc < 0) return rc;
    rc = avcodec_receive_packet(s->enc, s->pkt);
    if (rc < 0) return rc;
    if (s->pkt->pts != f->pts) return AVERROR_INVALIDDATA;
    *bytes = s->pkt->data;
    *key = !!(s->pkt->flags & AV_PKT_FLAG_KEY);
    return s->pkt->size;
}

/* Quality check only. This reference CPU decoder is excluded from all encoder timings. */
int video_reference(Session *s, uint8_t *bgra) {
    if (s->decompress)
        return tjDecompress2(s->decompress, s->jpeg, s->jpeg_size, bgra,
                             W, W*4, H, TJPF_BGRA, 0);
    if (!s->dec || !s->pkt) return -1;
    int rc = avcodec_send_packet(s->dec, s->pkt);
    if (rc < 0) return rc;
    AVFrame *f = s->dst;
    rc = avcodec_receive_frame(s->dec, f);
    if (rc < 0) return rc;
    if (f->width != W || f->height != H || f->pts != s->pkt->pts) return AVERROR_INVALIDDATA;
    if (f->format == AV_PIX_FMT_NV12)
        return NV12ToARGB(f->data[0],f->linesize[0],f->data[1],f->linesize[1],bgra,W*4,W,H);
    if (f->format != AV_PIX_FMT_YUV420P) return AVERROR_INVALIDDATA;
    return I420ToARGB(f->data[0],f->linesize[0],f->data[1],f->linesize[1],
                      f->data[2],f->linesize[2],bgra,W*4,W,H);
}

/* Check replayed H.264 frames independently with and without CBR filler. */
int video_replay(Session *s, const uint8_t *input, int len, uint8_t *output) {
    if (!s || !s->dec || !s->pkt || !input || !output || len < 5 || len > 8388608)
        return AVERROR(EINVAL);
    av_packet_unref(s->pkt);
    int rc = av_new_packet(s->pkt,len);
    if (rc < 0) return rc;
    memcpy(s->pkt->data,input,(size_t)len);
    s->pkt->pts = s->pts++;
    return video_reference(s,output);
}
