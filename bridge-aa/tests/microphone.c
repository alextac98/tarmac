#define main phone_program_main
#include "../src/aa_phone.c"
#undef main
#include <assert.h>
static int cap_n,cap_ch[8],cap_id[8];static unsigned char cap_b1[8];
static void cap_fn(int ch,int id,const void *d,size_t n){assert(cap_n<8);cap_ch[cap_n]=ch;cap_id[cap_n]=id;cap_b1[cap_n]=n>1?((const unsigned char*)d)[1]:0;cap_n++;}
int main(void){
 unsigned char offer[]={10,17,8,9,42,13,8,1,18,9,8,128,125,16,16,24,1};
 /* Nested sizes: service=15, source=11, configuration=7. */
 offer[1]=15;offer[5]=11;offer[9]=7;
 assert(find_microphone(offer,sizeof offer)==9&&mic_rate==16000);
 offer[sizeof offer-1]=2;assert(find_microphone(offer,sizeof offer)==-1);offer[sizeof offer-1]=1;
 assert(find_microphone(offer,sizeof offer-1)==-1);
 char path[100];snprintf(path,sizeof path,"/tmp/aa-mic-test-%ld",(long)getpid());setenv("AA_VIDEO_SOCKET",path,1);
 struct sockaddr_un a={0};a.sun_family=AF_UNIX;snprintf(a.sun_path,sizeof a.sun_path,"%s.mic",path);
 int sock=socket(AF_UNIX,SOCK_DGRAM,0);assert(sock>=0&&bind(sock,(struct sockaddr*)&a,sizeof a)==0);
 struct timeval timeout={0,100000};setsockopt(sock,SOL_SOCKET,SO_RCVTIMEO,&timeout,sizeof timeout);
 unsigned char body[]={0,0,0,0,0,0,0,1,0x12,0x34,0x56,0x78},packet[32];
 mic_rate=16000;mic_open=1;microphone_pcm(body,sizeof body,1);assert(recv(sock,packet,sizeof packet,0)==8);assert(packet[0]==0x80&&packet[1]==0x3e&&!memcmp(packet+4,body+8,4));
 mic_open=0;microphone_pcm(body,sizeof body,1);assert(recv(sock,packet,sizeof packet,0)<0);
 mic_open=1;microphone_pcm(body,9,1);assert(recv(sock,packet,sizeof packet,0)<0);
 /* 0x8006 response: support both (session=f1, value=f2) and (status=f1, session=f2), plus error rejection. */
 const unsigned char rsp_aasdk[]={0x08,0x03,0x10,0x00};
 mic_open=1;assert(microphone_on_open_response(rsp_aasdk,sizeof rsp_aasdk)==0&&mic_open==1&&mic_session==3);
 const unsigned char rsp_google[]={0x08,0x00,0x10,0x05};
 mic_open=1;assert(microphone_on_open_response(rsp_google,sizeof rsp_google)==0&&mic_open==1&&mic_session==5);
 const unsigned char rsp_omitted[]={0x08,0x00};
 mic_open=1;assert(microphone_on_open_response(rsp_omitted,sizeof rsp_omitted)==0&&mic_open==1&&mic_session==0);
 const unsigned char rsp_err[]={0x08,0xef,0xff,0xff,0xff,0xff,0xff,0xff,0xff,0xff,0x01};
 mic_open=1;assert(microphone_on_open_response(rsp_err,sizeof rsp_err)==-1&&mic_open==0);
 /* Verify find_media_status finds field 9 (MediaPlaybackStatusService) on ch=11. */
 const unsigned char ms_sdr[]={0x0a,0x04,0x08,0x0b,0x4a,0x00};
 assert(find_media_status(ms_sdr,sizeof ms_sdr)==11);
 /* Verify microphone_request sends VoiceSessionNotification (0x11) + MicrophoneRequest (0x8005). */
 send_hook=cap_fn;mic_channel=3;mic_ready=1;mic_open=0;mic_wanted=1;microphone_request();
 assert(cap_n==2&&cap_ch[0]==0&&cap_id[0]==0x11&&cap_b1[0]==1&&cap_ch[1]==3&&cap_id[1]==0x8005&&cap_b1[1]==1);
 mic_wanted=0;microphone_request();
 assert(cap_n==4&&cap_ch[2]==3&&cap_id[2]==0x8005&&cap_b1[2]==0&&cap_ch[3]==0&&cap_id[3]==0x11&&cap_b1[3]==2);
 /* Direct call capture must leave the playing sink and assistant alone. */
 cap_n=0;audio_call=audio_streaming=1;audio_channel=4;
 mic_wanted=1;microphone_request();
 assert(cap_n==1&&cap_id[0]==0x8005&&cap_b1[0]==1&&audio_streaming);
 uint64_t deadline=mic_capture.fallback_at;assert(deadline);
 microphone_poll(deadline-1);assert(cap_n==1);
 unsigned char clipped[]={0x00,0x80,0xff,0x7f};
 microphone_pcm(clipped,sizeof clipped,0);
 assert(recv(sock,packet,sizeof packet,0)==8&&!memcmp(packet+4,clipped,4));
 assert(mic_capture.frames==1&&mic_capture.clipped==2&&mic_capture.peak==32768&&!mic_capture.dropped);
 microphone_poll(deadline);assert(cap_n==1);
 mic_wanted=0;microphone_request();assert(cap_n==2&&cap_id[1]==0x8005&&!cap_b1[1]);
 /* No PCM after an apparently successful open. Fall back exactly once. */
 cap_n=0;mic_wanted=1;microphone_request();
 assert(!microphone_on_open_response(rsp_google,sizeof rsp_google));
 microphone_poll(mic_capture.fallback_at);microphone_poll(UINT64_MAX);
 assert(cap_n==3&&cap_id[1]==0x8002&&cap_id[2]==0x11&&cap_b1[2]==1);
 mic_wanted=0;microphone_request();
 assert(cap_n==5&&cap_id[3]==0x8005&&cap_id[4]==0x11&&cap_b1[4]==2);
 /* A rejected direct open needs a new mic request after voice START. */
 cap_n=0;mic_wanted=1;microphone_request();
 assert(microphone_on_open_response(rsp_err,sizeof rsp_err)<0);
 microphone_poll(now_us());assert(cap_n==3&&cap_id[1]==0x11&&cap_id[2]==0x8005&&mic_open);
 mic_wanted=0;microphone_request();
 assert(cap_n==5&&cap_id[4]==0x11&&cap_b1[4]==2);
 /* A slow radio can reject the direct request after the timeout sent
  * voice START. Retry the open in voice mode without a second START. */
 cap_n=0;mic_wanted=1;microphone_request();
 microphone_poll(mic_capture.fallback_at);
 assert(cap_n==2&&cap_id[1]==0x11);
 assert(microphone_on_open_response(rsp_err,sizeof rsp_err)<0);
 microphone_poll(now_us());
 assert(cap_n==3&&cap_id[2]==0x8005&&cap_b1[2]&&mic_open);
 assert(!microphone_on_open_response(rsp_google,sizeof rsp_google));
 microphone_pcm(body,sizeof body,1);
 assert(recv(sock,packet,sizeof packet,0)==8&&!memcmp(packet+4,body+8,4));
 mic_wanted=0;microphone_request();
 assert(cap_n==5&&cap_id[4]==0x11&&cap_b1[4]==2);
 /* Two consecutive rejections must not start a retry loop. */
 cap_n=0;mic_wanted=1;microphone_request();
 assert(microphone_on_open_response(rsp_err,sizeof rsp_err)<0);
 microphone_poll(now_us());
 assert(microphone_on_open_response(rsp_err,sizeof rsp_err)<0);
 microphone_poll(UINT64_MAX);assert(cap_n==3&&!mic_open);
 mic_wanted=0;microphone_request();
 assert(cap_n==4&&cap_id[3]==0x11&&cap_b1[3]==2);
 /* Silence is valid PCM. Only a radio STOP warrants retrying here. */
 cap_n=0;mic_wanted=1;microphone_request();
 unsigned char silence[4]={0};
 microphone_pcm(silence,sizeof silence,0);
 assert(recv(sock,packet,sizeof packet,0)==8&&!memcmp(packet+4,silence,4));
 microphone_poll(UINT64_MAX);assert(cap_n==1&&mic_open&&!mic_capture.voice);
 microphone_closed();microphone_poll(now_us());
 assert(cap_n==3&&cap_id[1]==0x11&&cap_id[2]==0x8005&&mic_open);
 mic_wanted=0;microphone_request();microphone_closed();microphone_poll(UINT64_MAX);
 assert(cap_n==5&&!mic_open&&!mic_capture.voice);
 /* A short call must never start the assistant after hangup. */
 cap_n=0;mic_wanted=1;microphone_request();mic_wanted=0;microphone_request();microphone_poll(UINT64_MAX);
 assert(cap_n==2&&!mic_open&&!mic_capture.voice);
 send_hook=NULL;
 int peers[2];assert(socketpair(AF_UNIX,SOCK_STREAM,0,peers)==0);live_peer=peers[0];live_disconnected=0;live_used=4;
 poll_live_disconnect();assert(live_peer>=0&&!live_disconnected);
 close(peers[1]);poll_live_disconnect();assert(live_peer==-1&&live_disconnected&&live_used==0);
 close(sock);unlink(a.sun_path);puts("Microphone discovery, format validation, timestamp removal, PCM forwarding and closed-stream gating: PASS");
}
