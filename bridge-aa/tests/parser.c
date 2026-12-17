#define main phone_program_main
#include "../src/aa_phone.c"
#undef main
#include <assert.h>
static int announced;
static void test_long_trace(void){
 char dir[]="/tmp/tarmac-trace-XXXXXX",path[128],old[132],line[200];
 assert(mkdtemp(dir));snprintf(path,sizeof path,"%s/session.log",dir);
 snprintf(old,sizeof old,"%s.old",path);assert(!setenv("AA_SESSION_TRACE",path,1));
 open_session_trace();assert(trace_fd>=0);
 for(int i=0;i<2;i++){
  session_trace("BEFORE_ROTATION %d",i);
  trace_lines=2000;session_trace("AFTER_ROTATION %d",i);
 }
 close(trace_fd);trace_fd=-1;
 FILE *f=fopen(old,"r");assert(f&&fgets(line,sizeof line,f)&&strstr(line,"AFTER_ROTATION 0"));
 assert(fgets(line,sizeof line,f)&&strstr(line,"BEFORE_ROTATION 1"));fclose(f);
 f=fopen(path,"r");assert(f&&fgets(line,sizeof line,f)&&strstr(line,"AFTER_ROTATION 1"));fclose(f);
 assert(!unlink(path)&&!unlink(old)&&!rmdir(dir));
}
static void check_announcement(int ch,int id,const void *data,size_t n){
 assert(ch==0&&id==5);
 assert(n==16&&!memcmp(data,"\x22\x06" "Tarmac" "\x2a\x06" "Tarmac",16));
 announced++;
}
int main(void){
 test_long_trace();
 send_hook=check_announcement;send_service_discovery();send_hook=NULL;
 assert(announced==1);
 size_t at=0;uint64_t v=0;
 unsigned char good[]={0xac,2};assert(varint(good,sizeof good,&at,&v)==0&&v==300);
 unsigned char truncated[]={0x80};at=0;assert(varint(truncated,1,&at,&v)<0);
 unsigned char overflow[]={255,255,255,255,255,255,255,255,255,255};at=0;assert(varint(overflow,sizeof overflow,&at,&v)<0);
 unsigned char discovery[]={10,6,8,3,26,2,8,3};assert(find_video(discovery,sizeof discovery)==3);
 unsigned char hevc[]={10,6,8,3,26,2,8,7};assert(find_video(hevc,sizeof hevc)==3&&selected_codec==7);
 unsigned char invalid[]={10,255,255,255,255,15};assert(find_video(invalid,sizeof invalid)==-1);
 unsigned char audio[]={10,6,8,4,26,2,8,1};assert(find_video(audio,sizeof audio)==-1);
 unsigned char inputs[]={10,4,8,20,34,0,10,4,8,8,34,0};uint64_t keys;
 assert(find_input(inputs,sizeof inputs,&keys)==8&&keys==0);
 puts("Parser bounds, varints and service selection: PASS");return 0;
}
