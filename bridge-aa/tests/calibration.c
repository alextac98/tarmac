/* SPDX-License-Identifier: GPL-3.0-or-later */
#define main phone_program_main
#include "../src/aa_phone.c"
#undef main
#include <assert.h>

static void check_geometry(struct display_geometry g,int scale_x,int scale_y,int bias_x,int bias_y){
 struct point taps[3];
 for(unsigned i=0;i<3;i++){
  struct point p=calibration_target(g,i);
  taps[i]=(struct point){scale_x*p.x+bias_x,scale_y*p.y+bias_y};
 }
 struct touch_transform t;
 assert(fit_touch(taps,&t));
 for(unsigned col=g.margin_w/2;col<g.width-(g.margin_w+1)/2;col++){
  unsigned row=g.margin_h/2+col%(g.height-g.margin_h);
  unsigned x=scale_x*col+bias_x,y=scale_y*row+bias_y;
  assert(calibrated_touch(g,t,&x,&y)&&x==col&&y==row);
 }
}

int main(void){
 struct display_geometry g={1920,1080,926,0,800,450};
 check_geometry(g,1,1,-463,0);
 check_geometry(g,1,1,0,0);
 check_geometry((struct display_geometry){1280,720,0,0,1280,720},3,2,20,65);
 check_geometry((struct display_geometry){800,480,185,33,800,450},1,1,-92,-16);
 check_geometry((struct display_geometry){800,480,0,32,0,0},2,3,0,-48);
 struct point taps[]={{124,181},{868,179},{499,899}};
 struct touch_transform t,loaded;
 assert(fit_touch(taps,&t));
 unsigned x=497,y=540;
 assert(calibrated_touch(g,t,&x,&y)&&abs((int)x-960)<=1&&y==540);
 const struct point rejected[][3]={
  {{10,10},{10,10},{10,10}}, {{50,50},{12,50},{31,99}},
  {{50,50},{600,50},{325,25}}, {{50,50},{600,200},{325,430}},
  {{50,50},{600,50},{60,430}},
 };
 for(unsigned i=0;i<sizeof rejected/sizeof *rejected;i++)assert(!fit_touch(rejected[i],&t));
 char dir[]="/tmp/tarmac-calibration.XXXXXX",settings[256],path[256];
 assert(mkdtemp(dir));
 snprintf(settings,sizeof settings,"%s/options.txt",dir);
 assert(!setenv("AA_SETTINGS_FILE",settings,1));
 assert(!load_touch(g,&loaded)&&store_touch(g,&t)&&load_touch(g,&loaded));
 assert(!memcmp(&loaded,&t,sizeof t));
 assert(calibration_path(g,path,sizeof path));
 struct stat st;
 assert(!stat(path,&st)&&(st.st_mode&0777)==0600);
 g.touch_h++;assert(!load_touch(g,&loaded));g.touch_h--;
 g.margin_w++;assert(!load_touch(g,&loaded));g.margin_w--;
 struct touch_transform broken={0};
 assert(!store_touch(g,&broken)&&load_touch(g,&loaded));
 const char *bad[]={"0 0 0 0\n","1 600 2 800","1 600 2 800\ntrailing","999999999 600 2 800\n","-20 300 30 300\n"};
 for(unsigned i=0;i<sizeof bad/sizeof *bad;i++){
  FILE *f=fopen(path,"w");assert(f);fputs(bad[i],f);fclose(f);
  assert(!load_touch(g,&loaded));
 }
 assert(store_touch(g,NULL)&&!load_touch(g,&loaded));
 assert(!symlink("/dev/null",path)&&!load_touch(g,&loaded));
 assert(!unlink(path)&&!rmdir(dir));
 puts("Touch calibration: axis scales, margins, validation, persistence and isolation PASS");
}
