/* 1280x720, 8-bit, low-delay HEVC, Intel UHD 630. Each input is one access unit.
 * Reuse the hardware implementation installed in System32 by the Intel driver.
 * The application owns the input buffer and all decoded surfaces. */
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <malloc.h>
#include <mfxvideo.h>

enum { WIDTH=1280, HEIGHT=720, PLANESIZE=WIDTH*HEIGHT, MAX_FRAMES=32, MAX_BYTES=8388608 };

#define API_LIST(X) \
    X(MFXInit) X(MFXClose) X(MFXQueryIMPL) \
    X(MFXVideoDECODE_DecodeHeader) X(MFXVideoDECODE_QueryIOSurf) \
    X(MFXVideoDECODE_Init) X(MFXVideoDECODE_DecodeFrameAsync) \
    X(MFXVideoCORE_SyncOperation) X(MFXVideoDECODE_Close)
#define API_FIELD(fn) __typeof__(&fn) fn;

typedef struct {
    HMODULE library;
    API_LIST(API_FIELD)
    mfxSession session;
    mfxFrameSurface1 surfaces[MAX_FRAMES];
    mfxU8 *plane[MAX_FRAMES], *input, *out;
    unsigned count, pitch, height;
    mfxU64 pts;
    int ready;
} Qsv;

void qsv_close(void *handle) {
    Qsv *q=handle;
    if (!q) return;
    if (q->session) {
        if (q->ready) q->MFXVideoDECODE_Close(q->session);
        q->MFXClose(q->session);
    }
    for (unsigned i=0; i<MAX_FRAMES; ++i) _aligned_free(q->plane[i]);
    _aligned_free(q->input);
    _aligned_free(q->out);
    if (q->library) FreeLibrary(q->library);
    free(q);
}

#define API_LOAD(fn) do { \
    FARPROC f=GetProcAddress(q->library,#fn); \
    if (!f) goto fail; \
    _Static_assert(sizeof(q->fn)==sizeof(f),"Win64 function pointer mismatch"); \
    memcpy(&q->fn,&f,sizeof(f)); \
} while(0);

void *qsv_open(int id) {
    if (id!=2) return NULL;
    Qsv *q=calloc(1,sizeof(*q));
    if (!q) return NULL;
    q->library=LoadLibraryExW(L"libmfxhw64.dll",NULL,LOAD_LIBRARY_SEARCH_SYSTEM32);
    if (!q->library) goto fail;
    API_LIST(API_LOAD)
    mfxVersion version={0};
    version.Major=1;
    version.Minor=19;
    mfxIMPL actual=0;
    mfxStatus status=q->MFXInit(MFX_IMPL_HARDWARE | MFX_IMPL_VIA_D3D11,&version,&q->session);
    if (status!=MFX_ERR_NONE || !q->session) {
        fprintf(stderr,"Intel MFXInit: %d\n", (int)status);
        goto fail;
    }
    if (q->MFXQueryIMPL(q->session,&actual)!=MFX_ERR_NONE ||
        MFX_IMPL_BASETYPE(actual)!=MFX_IMPL_HARDWARE) goto fail;
    q->input=_aligned_malloc(MAX_BYTES+64,64);
    q->out=_aligned_malloc(PLANESIZE*3/2,64);
    if (!q->input || !q->out) goto fail;
    return q;
fail:
    qsv_close(q);
    return NULL;
}

static int suitable(const mfxFrameInfo *v) {
    return v->FourCC==MFX_FOURCC_NV12 && v->ChromaFormat==MFX_CHROMAFORMAT_YUV420 &&
           v->Width>=WIDTH && v->Width<=1344 && v->Height>=HEIGHT && v->Height<=768 &&
           v->CropX==0 && v->CropY==0 && v->CropW==WIDTH && v->CropH==HEIGHT &&
           (v->BitDepthLuma==0 || v->BitDepthLuma==8) &&
           (v->BitDepthChroma==0 || v->BitDepthChroma==8);
}

static int setup(Qsv *q,mfxBitstream stream) {
    mfxVideoParam par={0};
    mfxFrameAllocRequest request={0};
    par.mfx.CodecId=MFX_CODEC_HEVC;
    mfxStatus status=q->MFXVideoDECODE_DecodeHeader(q->session,&stream,&par);
    if (status!=MFX_ERR_NONE || !suitable(&par.mfx.FrameInfo)) {
        fprintf(stderr,"Quick Sync header: %d, %u x %u\n",(int)status,
                (unsigned)par.mfx.FrameInfo.CropW,(unsigned)par.mfx.FrameInfo.CropH);
        return 0;
    }
    par.IOPattern=MFX_IOPATTERN_OUT_SYSTEM_MEMORY;
    par.AsyncDepth=1;
    status=q->MFXVideoDECODE_QueryIOSurf(q->session,&par,&request);
    if (status!=MFX_ERR_NONE || !suitable(&request.Info) ||
        request.NumFrameSuggested<1 || request.NumFrameSuggested>=MAX_FRAMES) {
        fprintf(stderr,"Quick Sync surfaces: %d\n",(int)status);
        return 0;
    }
    q->count=request.NumFrameSuggested+1;
    q->pitch=(request.Info.Width+63u)&~63u;
    q->height=(request.Info.Height+31u)&~31u;
    unsigned luma=q->pitch*q->height;
    for (unsigned i=0; i<q->count; ++i) {
        mfxFrameSurface1 *s=&q->surfaces[i];
        q->plane[i]=_aligned_malloc(luma*3/2,64);
        if (!q->plane[i]) return 0;
        memset(q->plane[i],0,luma*3/2);
        s->Info=request.Info;
        s->Data.Pitch=(mfxU16)q->pitch;
        s->Data.Y=q->plane[i];
        s->Data.UV=q->plane[i]+luma;
    }
    status=q->MFXVideoDECODE_Init(q->session,&par);
    if (status!=MFX_ERR_NONE) {
        fprintf(stderr,"Quick Sync decoder initialization: %d\n",(int)status);
        return 0;
    }
    q->ready=1;
    return 1;
}

const uint8_t *qsv_frame(void *handle, const uint8_t *data, uint32_t len, uint32_t *pitch) {
    Qsv *q=handle;
    if (!q || !pitch || !data || len<5 || len>MAX_BYTES) return NULL;
    memcpy(q->input,data,len);
    memset(q->input+len,0,64);
    mfxBitstream stream={0};
    stream.Data=q->input;
    stream.MaxLength=MAX_BYTES;
    stream.DataLength=len;
    stream.DataFlag=MFX_BITSTREAM_COMPLETE_FRAME;
    stream.TimeStamp=q->pts;
    stream.DecodeTimeStamp=(mfxI64)q->pts;
    if (!q->ready && !setup(q,stream)) return NULL;
    mfxFrameSurface1 *surface=NULL, *decoded=NULL;
    mfxSyncPoint sync=NULL;
    mfxStatus status=MFX_WRN_DEVICE_BUSY;
    for (unsigned attempt=0;attempt<32 && status==MFX_WRN_DEVICE_BUSY;attempt++) {
        surface=NULL;
        for (unsigned i=0;i<q->count;i++) {
            if (!q->surfaces[i].Data.Locked) {surface=&q->surfaces[i];break;}
        }
        if (!surface) return NULL;
        status=q->MFXVideoDECODE_DecodeFrameAsync(q->session,&stream,surface,&decoded,&sync);
        if (status==MFX_WRN_DEVICE_BUSY) Sleep(1);
    }
    if (status!=MFX_ERR_NONE || !decoded || !sync) {
        fprintf(stderr,"Quick Sync frame: %d\n",(int)status);
        return NULL;
    }
    if (q->MFXVideoCORE_SyncOperation(q->session,sync,1500)!=MFX_ERR_NONE) return NULL;
    unsigned index=0;
    while (index<q->count && &q->surfaces[index]!=decoded) ++index;
    if (index==q->count || !suitable(&decoded->Info) || decoded->Data.Corrupted ||
        decoded->Data.TimeStamp!=q->pts || decoded->Data.Pitch!=q->pitch ||
        decoded->Data.Y!=q->plane[index] || decoded->Data.UV!=q->plane[index]+q->pitch*q->height) {
        fprintf(stderr,"Quick Sync produced an unexpected or damaged frame\n");
        return NULL;
    }
    for (unsigned i=0;i<HEIGHT;i++) memcpy(q->out+i*WIDTH,decoded->Data.Y+i*q->pitch,WIDTH);
    for (unsigned i=0;i<HEIGHT/2;i++) memcpy(q->out+PLANESIZE+i*WIDTH,decoded->Data.UV+i*q->pitch,WIDTH);
    q->pts+=1500;
    *pitch=WIDTH;
    return q->out;
}
