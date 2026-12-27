/* SPDX-License-Identifier: GPL-3.0-or-later */
#ifndef TARMAC_TOUCH_CALIBRATION_H
#define TARMAC_TOUCH_CALIBRATION_H

/* One snapshot per AA service discovery, exported to the Rust applications
 * as video.sock.display in this field order. Margins are totals. */
struct display_geometry {
 unsigned width,height,margin_w,margin_h,touch_w,touch_h;
};
struct point { int x,y; };
enum { TARGET_COUNT=3 };
struct touch_transform {
 /* Input endpoints for two independent linear maps. Y uses twice the
  * input units to preserve the average of the two upper taps. */
 int left,right,top2,bottom2;
};

static int usable_display(struct display_geometry g){
 return g.width>=320 && g.height>=240 && g.margin_w<=g.width-320 && g.margin_h<=g.height-240;
}

/* Put targets well apart but away from the bezel. Both renderer and fitter
 * use these same physical pixels. The third target checks the X midpoint. */
static struct point calibration_target(struct display_geometry g,unsigned index){
 int w=(int)(g.width-g.margin_w), h=(int)(g.height-g.margin_h);
 int left=g.margin_w/2, top=g.margin_h/2;
 int inset_x=w/8, inset_y=h/6;
 return (struct point){left+(index==0?inset_x:index==1?w-1-inset_x:w/2),
                       top+(index==2?h-1-inset_y:inset_y)};
}

static int valid_transform(struct touch_transform t){
 /* Reject near-coincident samples: a span below 32 raw units is too
  * coarse to place controls accurately on even the smallest AA display. */
 return t.left>=0 && t.left<=UINT16_MAX && t.right<=UINT16_MAX &&
        t.top2>=0 && t.top2<=2*UINT16_MAX && t.bottom2<=2*UINT16_MAX &&
        t.right>=t.left+32 && t.bottom2>=t.top2+64;
}

static int fit_touch(const struct point p[TARGET_COUNT],struct touch_transform *out){
 struct touch_transform t={p[0].x,p[1].x,p[0].y+p[1].y,2*p[2].y};
 if(!valid_transform(t))return 0;
 /* An axis-aligned touchscreen gives two independent consistency checks.
  * Allow finger placement error up to 1/16 of each sampled span. */
 if(abs(2*p[2].x-t.left-t.right)*8>t.right-t.left ||
    abs(p[0].y-p[1].y)*32>t.bottom2-t.top2)return 0;
 *out=t;
 return 1;
}

static unsigned map_axis(int raw,int a,int b,int first,int last,int origin,int size){
 int64_t delta=(int64_t)(raw-a)*(last-first);
 int mapped=first+(int)((delta+(delta<0?-1:1)*((b-a)/2))/(b-a));
 if(mapped<origin)return origin;
 if(mapped>=origin+size)return origin+size-1;
 return mapped;
}
static int calibrated_touch(struct display_geometry g,struct touch_transform t,unsigned *x,unsigned *y){
 struct point a=calibration_target(g,0),b=calibration_target(g,1),c=calibration_target(g,2);
 /* Allow extrapolation out to the bezel and a little overscan. A wildly
  * out-of-range packet must not become an unintended tap on an edge. */
 int dx=t.right-t.left,dy=t.bottom2-t.top2;
 if((int)*x<t.left-dx/2 || (int)*x>t.right+dx/2 ||
    2*(int)*y<t.top2-dy/2 || 2*(int)*y>t.bottom2+dy/2)return 0;
 *x=map_axis(*x,t.left,t.right,a.x,b.x,g.margin_w/2,g.width-g.margin_w);
 *y=map_axis(2 * (int)*y,t.top2,t.bottom2,a.y,c.y,g.margin_h/2,g.height-g.margin_h);
 return 1;
}

static int settings_path(const char *name,char *path,size_t capacity){
 const char *settings=getenv("AA_SETTINGS_FILE");
 if(!settings)settings="/persist/aa-settings/options.txt";
 const char *slash=strrchr(settings,'/');
 int prefix=slash?(int)(slash-settings+1):0;
 int n=snprintf(path,capacity,"%.*s%s",prefix,settings,name);
 return n>0&&(size_t)n<capacity;
}

/* Store only the fitted endpoints. File names include the full negotiated
 * geometry so changing resolution never reuses or destroys another fit. */
static int calibration_path(struct display_geometry g,char *path,size_t capacity){
 char name[96];
 snprintf(name,sizeof name,"touch-v1-%ux%u-%ux%u-%ux%u.txt",
          g.width,g.height,g.margin_w,g.margin_h,g.touch_w,g.touch_h);
 return settings_path(name,path,capacity);
}

static int load_touch(struct display_geometry g,struct touch_transform *out){
 char path[4096],text[64],expected[64];
 if(!calibration_path(g,path,sizeof path))return 0;
 int f=open(path,O_RDONLY|O_NOFOLLOW|O_NONBLOCK|O_CLOEXEC);
 if(f<0)return 0;
 ssize_t n=read(f,text,sizeof text-1);
 close(f);
 if(n<=0 || n>=sizeof text-1)return 0;
 text[n]=0;
 struct touch_transform t;
 if(sscanf(text,"%6d %6d %6d %6d",&t.left,&t.right,&t.top2,&t.bottom2)!=4 || !valid_transform(t))return 0;
 int len=snprintf(expected,sizeof expected,"%d %d %d %d\n",t.left,t.right,t.top2,t.bottom2);
 if(len!=n||memcmp(expected,text,n))return 0;
 *out=t;
 return 1;
}

static int store_touch(struct display_geometry g,const struct touch_transform *t){
 char path[4096],tmp[sizeof path+16];
 if(!calibration_path(g,path,sizeof path))return 0;
 if(!t){
  if(unlink(path)&&errno!=ENOENT)return 0;
 }else{
  if(!valid_transform(*t))return 0;
  snprintf(tmp,sizeof tmp,"%s.XXXXXX",path);
  int f=mkstemp(tmp);
  if(f<0)return 0;
  int ok=dprintf(f,"%d %d %d %d\n",t->left,t->right,t->top2,t->bottom2)>0 && !fsync(f);
  if(close(f)||!ok||rename(tmp,path)){unlink(tmp);return 0;}
 }
 char *slash=strrchr(path,'/');
 if(slash)*slash=0;
 int dir=open(slash?(*path?path:"/"):".",O_DIRECTORY|O_RDONLY|O_CLOEXEC);
 if(dir>=0){fsync(dir);close(dir);}
 return 1;
}
#endif
