#define main phone_program_main
#include "../src/aa_phone.c"
#undef main
#include <assert.h>

static void expect_report(int receiver,unsigned char type,unsigned char state){
 unsigned char report[2];
 assert(recv(receiver,report,sizeof report,MSG_DONTWAIT)==sizeof report);
 assert(report[0]==type&&report[1]==state);
}

static void expect_touch(int receiver,unsigned char action,unsigned x,unsigned y){
 unsigned char report[6];
 unsigned char expected[]={action,x&255,x>>8,y&255,y>>8};
 assert(recv(receiver,report,sizeof report,MSG_DONTWAIT)==sizeof expected);
 assert(!memcmp(expected,report,sizeof expected));
}

static void test_auto_touch(void){
 /* Google DHU 2.1 sent visible coordinates at the corners, edge midpoints
  * and center. Repeat with matching, unrelated and missing input grids. */
 const struct display_geometry offers[]={
  {1920,1080,926,0,994,1080},{1280,720,618,0,662,720},
  {800,480,184,0,616,480},{800,480,0,32,800,448},
  {1920,1080,0,0,1920,1080},{800,480,185,33,615,447}
 };
 for(size_t i=0;i<sizeof offers/sizeof *offers;i++){
  geometry=offers[i];
  unsigned w=geometry.touch_w,h=geometry.touch_h;
  const unsigned cols[]={0,w/2,w-1},rows[]={0,h/2,h-1};
  for(int grid=0;grid<3;grid++){
   if(grid==1){geometry.touch_w=800;geometry.touch_h=450;}
   if(grid==2)geometry.touch_w=geometry.touch_h=0;
   for(unsigned j=0;j<9;j++){
    unsigned u=cols[j%3],v=rows[j/3];
    for(int act=0;act<2;act++){
     unsigned x=u,y=v;
     assert(!map_touch(act,&x,&y)&&gesture_map==TOUCH_VISIBLE);
     assert(x==geometry.margin_w/2+u&&y==geometry.margin_h/2+v);
    }
   }
  }
 }
 geometry=(struct display_geometry){1920,1080,926,0,800,450};
 unsigned x=994,y=540;
 assert(map_touch(0,&x,&y));
 x=497;assert(map_touch(1,&x,&y));
 assert(!map_touch(0,&x,&y)&&x==960&&y==540);
 touch_override=TOUCH_GRID; /* the drag retains the original mapping */
 x=999;y=500;assert(!map_touch(2,&x,&y)&&x==1456&&y==500);
 x=UINT16_MAX;y=0;assert(!map_touch(1,&x,&y)&&x==1456&&y==500);
 assert(map_touch(1,&x,&y));
 touch_override=TOUCH_AUTO;
}

static void test_touch_trial(void){
 set_touch_map(TOUCH_VISIBLE,-17,0);
 test_touch_map(TOUCH_GRID,0,100);
 check_touch_trial(15000099,1);
 assert(touch_override==TOUCH_GRID&&touch_trial.deadline);
 test_touch_map(TOUCH_VIDEO,0,1000); /* cannot extend or replace a trial */
 check_touch_trial(15000100,1);
 assert(touch_override==TOUCH_VISIBLE&&touch_trim==-17&&!touch_trial.deadline);
 test_touch_map(TOUCH_VISIBLE,100,200);
 end_touch_trial(1);
 check_touch_trial(16000000,1);
 assert(touch_trim==100&&!touch_trial.deadline);
 test_touch_map(TOUCH_AUTO,0,300);
 sensor_last_speed_e3=1;
 check_touch_trial(301,1);
 assert(touch_override==TOUCH_VISIBLE&&touch_trim==100&&!touch_trial.deadline);
 test_touch_map(TOUCH_VIDEO,0,302);
 assert(!touch_trial.deadline);
 sensor_last_speed_e3=-1;
 test_touch_map(TOUCH_GRID,0,400);
 check_touch_trial(401,0);
 assert(touch_override==TOUCH_VISIBLE&&!touch_trial.deadline);
 set_touch_map(TOUCH_AUTO,0,0);
}

static void test_touch(int receiver){
 /* Subaru input offer on channel 2, with a separate 800x450 touchscreen. */
 const unsigned char offer[]={10,29,8,2,34,25,10,11,0x54,0x57,0x58,0x7e,0x7f,0x81,0x80,4,0x84,0x80,4,
                              18,10,8,0xa0,6,16,0xc2,3,24,1,32,0};
 uint64_t keys;
 assert(find_input(offer,sizeof offer,&keys)==2&&keys==0x118c8000);
 assert(!(keys&(input_key_mask(0x18)|input_key_mask(0x19))));
 assert(geometry.touch_w==800&&geometry.touch_h==450);
 geometry.width=1920;geometry.height=1080;geometry.margin_w=926;
 touch_override=TOUCH_GRID; /* manual grid remains available */
 const unsigned char center[]={26,10,10,6,8,0x90,3,16,0xe1,1,24,0};
 forward_touch(center,sizeof center);expect_touch(receiver,1,961,541);
 const unsigned char edge[]={26,10,10,6,8,0x9f,6,16,0xc1,3,24,1};
 forward_touch(edge,sizeof edge);expect_touch(receiver,0,1919,1079);
 const unsigned char origin[]={26,8,10,4,8,0,16,0,24,2};
 forward_touch(origin,sizeof origin);expect_touch(receiver,1,0,0);
 const unsigned char outside[]={26,10,10,6,8,0xa0,6,16,0xc1,3,24,0};
 const unsigned char overflow[]={26,12,10,8,8,0x80,0x80,0x80,0x80,16,16,1,24,0};
 forward_touch(outside,sizeof outside);forward_touch(overflow,sizeof overflow);
 /* The Subaru's first System tap is inside the nominal grid. It must
  * get the same horizontal offset as a tap outside the grid. */
 const struct point taps[]={{124,180},{869,180},{497,899}};
 assert(fit_touch(taps,&saved_touch));has_calibration=1;touch_override=TOUCH_AUTO;
 const unsigned char system_press[]={26,9,10,5,8,52,16,0x9a,3,24,0};
 const unsigned char visible_press[]={26,8,10,6,8,0xd1,1,16,0xf5,5}; /* implicit PRESS */
 const unsigned char drag[]={26,10,10,6,8,0x90,3,16,0xe1,1,24,2};
 const unsigned char invalid[]={26,10,10,6,8,0x80,15,16,0xe1,1,24,0};
 forward_touch(invalid,sizeof invalid);forward_touch(overflow,sizeof overflow);
 assert(gesture_map==TOUCH_CALIBRATED);
 forward_touch(system_press,sizeof system_press);expect_touch(receiver,1,515,410);
 forward_touch(visible_press,sizeof visible_press);expect_touch(receiver,1,672,757);
 assert(gesture_map==TOUCH_CALIBRATED);
 forward_touch(drag,sizeof drag);expect_touch(receiver,1,863,225);
 forward_touch(edge,sizeof edge);expect_touch(receiver,0,1262,449);
 forward_touch(visible_press,sizeof visible_press);expect_touch(receiver,1,672,757);
 unsigned char far_release[sizeof invalid];
 memcpy(far_release,invalid,sizeof invalid);far_release[sizeof invalid-1]=1;
 forward_touch(far_release,sizeof far_release);expect_touch(receiver,0,672,757);
 forward_touch(far_release,sizeof far_release); /* no double release */
 /* No dead zones or grid rescaling across the entire 994-pixel width. */
 for(unsigned col=0;col<994;col++){
  unsigned x=col,y=col%2?1079:0;
  assert(!map_touch(0,&x,&y)&&x==463+col&&y==(col%2?1079:0));
 }
 unsigned x=997,y=540;
 assert(!map_touch(1,&x,&y)&&x==1456&&y==540); /* drag off the right */
 x=1800;assert(map_touch(0,&x,&y)&&map_touch(1,&x,&y));
 x=497;assert(!map_touch(0,&x,&y)&&x==960&&y==540);
 touch_override=TOUCH_VISIBLE;touch_trim=-100;
 x=497;assert(!map_touch(1,&x,&y)&&x==960); /* pinned until release */
 x=0;assert(!map_touch(0,&x,&y)&&x==463);
 touch_trim=100;x=993;assert(!map_touch(0,&x,&y)&&x==1456);
 const unsigned char malformed_press[]={26,9,10,6,8,0xa0,5,16,0xf5,5,24};
 forward_touch(malformed_press,sizeof malformed_press);
 assert(find_input(offer,sizeof offer,&keys)==2&&!has_calibration);
 forward_touch(center,sizeof center);expect_touch(receiver,1,863,225);
 /* A new offer recomputes the origin independently of the reported grid. */
 geometry.width=800;geometry.height=480;geometry.margin_w=184;
 forward_touch(center,sizeof center);expect_touch(receiver,1,492,225);
 x=400;y=470;assert(!map_touch(0,&x,&y)&&x==492&&y==470);
 x=400;
 touch_override=TOUCH_VIDEO;assert(!map_touch(0,&x,&y)&&x==400&&y==470);
 touch_override=TOUCH_VISIBLE;
 x=308;assert(!map_touch(0,&x,&y)&&x==400&&y==470);
 geometry.margin_w=UINT32_MAX;
 x=308;assert(!map_touch(0,&x,&y)&&x==308);
 assert(find_input(offer,sizeof offer,&keys)==2);
 geometry.margin_w=0;
 forward_touch(center,sizeof center);expect_touch(receiver,1,400,225);
 forward_touch(edge,sizeof edge);expect_touch(receiver,0,799,449);
 /* Missing, incomplete, degenerate or oversized grids use display pixels. */
 const unsigned char missing[]={10,4,8,2,34,0};
 assert(find_input(missing,sizeof missing,&keys)==2);
 assert(!geometry.touch_w&&!geometry.touch_h);
 forward_touch(center,sizeof center);expect_touch(receiver,1,400,225);
 const unsigned char malformed[]={18,4,8,1,16,2};
 select_touchscreen(malformed,sizeof malformed);assert(!geometry.touch_w&&!geometry.touch_h);
 const unsigned char partial[]={18,3,8,100,16};
 select_touchscreen(partial,sizeof partial);assert(!geometry.touch_w&&!geometry.touch_h);
 const unsigned char huge[]={18,6,8,0x80,0x80,4,16,80};
 select_touchscreen(huge,sizeof huge);assert(!geometry.touch_w&&!geometry.touch_h);
}

int main(void){
 char bridge[64];
 snprintf(bridge,sizeof bridge,"/tmp/car-controls-%ld",(long)getpid());
 assert(setenv("AA_VIDEO_SOCKET",bridge,1)==0);
 struct sockaddr_un address={.sun_family=AF_UNIX};
 snprintf(address.sun_path,sizeof address.sun_path,"%s.touch",bridge);
 int receiver=socket(AF_UNIX,SOCK_DGRAM,0);
 assert(receiver>=0&&bind(receiver,(struct sockaddr*)&address,sizeof address)==0);

 unsigned char bindings[64];
 /* DHU rejects the whole subscription when offered only a subset of the keys we request.
  * Encode as proto2 unpacked repeated int32 (0x08 <varint>) for full Uconnect VP2 + DHU compatibility. */
 const unsigned char offer[]={10,7,0x55,0x57,0x20,0x80,0x80,0x04,0x58,8,0x06};
 const unsigned char expected[]={8,0x06,8,0x55,8,0x57,8,0x58,8,0x80,0x80,0x04};
 size_t size=encode_input_bindings(bindings,offered_input_keys(offer,sizeof offer));
 assert(size==sizeof expected&&!memcmp(bindings,expected,size));
 assert(encode_input_bindings(bindings,0)==0);

 /* Receive an incoming key press and release in the same protobuf event group. */
 const unsigned char calls[]={34,12,10,4,8,6,16,1,10,4,8,6,16,0};
 forward_car_controls(calls,sizeof calls);
 expect_report(receiver,0x21,3);
 expect_report(receiver,0x21,0x85);
 const unsigned char mute[]={34,12,10,4,8,0x5b,16,1,10,4,8,0x5b,16,0};
 forward_car_controls(mute,sizeof mute);
 expect_report(receiver,0x21,4);
 expect_report(receiver,0x21,0x85);
 /* Other radios can advertise both volume controls. Bind only offered keys. */
 const unsigned char volume_offer[]={10,2,0x18,0x19};
 const unsigned char volume_bindings[]={8,0x18,8,0x19};
 size=encode_input_bindings(bindings,offered_input_keys(volume_offer,sizeof volume_offer));
 assert(size==sizeof volume_bindings&&!memcmp(bindings,volume_bindings,size));
 const unsigned char volume[]={34,12,10,4,8,0x18,16,1,10,4,8,0x19,16,1};
 forward_car_controls(volume,sizeof volume);
 expect_report(receiver,0x20,7);
 expect_report(receiver,0x20,8);
 const unsigned char next[]={34,6,10,4,8,0x57,16,1};
 forward_car_controls(next,sizeof next);
 expect_report(receiver,0x20,4);
 const unsigned char voice[]={34,6,10,4,8,0x54,16,1};
 forward_car_controls(voice,sizeof voice);
 expect_report(receiver,0x22,1);
 const unsigned char voice_long[]={34,8,10,6,8,0x54,16,1,32,1};
 forward_car_controls(voice_long,sizeof voice_long);
 expect_report(receiver,0x22,2);
 const unsigned char assist[]={34,7,10,5,8,0xdb,0x01,16,1};
 forward_car_controls(assist,sizeof assist);
 expect_report(receiver,0x22,1);
 const unsigned char enter[]={34,6,10,4,8,0x42,16,1};
 forward_car_controls(enter,sizeof enter);
 expect_report(receiver,0x23,1);
 const unsigned char answer[]={34,6,10,4,8,5,16,1};
 forward_car_controls(answer,sizeof answer);
 expect_report(receiver,0x21,1);
 const unsigned char hook[]={34,6,10,4,8,0x4f,16,1};
 forward_car_controls(hook,sizeof hook);
 expect_report(receiver,0x21,0x80);
 const unsigned char tel[]={34,8,10,6,8,0x84,0x80,4,16,1};
 forward_car_controls(tel,sizeof tel);
 expect_report(receiver,0x21,0x80);
 const unsigned char tel_long[]={34,10,10,8,8,0x84,0x80,4,16,1,32,1};
 forward_car_controls(tel_long,sizeof tel_long);
 expect_report(receiver,0x21,0x82);
 const unsigned char hook_long[]={34,16,10,6,8,0x4f,16,1,32,1,10,6,8,0x4f,16,0,32,1};
 forward_car_controls(hook_long,sizeof hook_long);
 expect_report(receiver,0x21,0x82);
 expect_report(receiver,0x21,0x83);
 /* Holding the phone button opens Phone. A held end button stays end. */
 const unsigned char separate[]={34,16,10,6,8,5,16,1,32,1,10,6,8,6,16,1,32,1};
 forward_car_controls(separate,sizeof separate);
 expect_report(receiver,0x21,0x82);
 expect_report(receiver,0x21,3);
 /* No side effects from malformed input, even with a valid key prefix. */
 const unsigned char duplicate[]={34,8,10,6,8,5,16,1,8,6};
 const unsigned char truncated[]={34,7,10,5,8,6,16,1,32};
 const unsigned char bad_down[]={34,6,10,4,8,6,16,2};
 const unsigned char wrapped[]={34,10,10,8,8,0x86,0x80,0x80,0x80,0x10,16,1};
 forward_car_controls(duplicate,sizeof duplicate);
 forward_car_controls(truncated,sizeof truncated);
 forward_car_controls(bad_down,sizeof bad_down);
 forward_car_controls(wrapped,sizeof wrapped);
 const unsigned char wheel[]={50,17,10,15,8,0x80,0x80,4,16,
                              0xfe,0xff,0xff,0xff,0xff,0xff,0xff,0xff,0xff,1};
 forward_car_controls(wheel,sizeof wheel);
 expect_report(receiver,0x25,0xfe);
 const unsigned char unknown[]={34,6,10,4,8,0x60,16,1};
 forward_car_controls(unknown,sizeof unknown);
 test_auto_touch();
 test_touch_trial();
 test_touch(receiver);
 unsigned char pending;
 assert(recv(receiver,&pending,1,MSG_DONTWAIT)==-1&&errno==EAGAIN);
 /* A screen-only EOF must not disable cluster controls, even before
  * call audio opens. A crash leaves the socket path but no live peer. */
 update_phone_status(4);
 live_disconnected=1;
 check_live_phone(1000000);
 live_disconnected=0;
 assert(phone_state==4);
 phone_status_ready=1;
 const unsigned char cluster[]={10,2,8,7};
 phone_status_input(cluster,sizeof cluster);
 expect_report(receiver,0x21,0x81);
 phone_status_ready=0;
 close(receiver);
 check_live_phone(2000000);
 assert(!phone_state);
 unlink(address.sun_path);
 puts("Car controls: termination, next track, Siri, signed rotary events and unknown key: PASS");
}
