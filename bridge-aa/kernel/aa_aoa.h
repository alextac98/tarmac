/* SPDX-License-Identifier: GPL-2.0 */
/* Validate the AOA 1.0 EP0 requests without depending on kernel types. */
static inline int aa_aoa_length(unsigned type,unsigned request,unsigned value,unsigned index,unsigned length)
{
 if(value)return -1;
 switch(request){
 case 51:return type==0xc0 && index==0 && length==2 ? 2 : -1;
 case 52:
  /* Some Subaru head units send a zero-byte URI during accessory discovery. */
  return type==0x40 && index<6 && (length>0 || index==4) && length<=256 ? (int)length : -1;
 case 53:return type==0x40 && index==0 && length==0 ? 0 : -1;
 case 58:return type==0x40 && index==0 && length==0 ? 0 : -1; /* Disable deprecated USB audio only. */
 default:return -1;
 }
}

/* Android f_accessory iInterface. Uconnect VP2 USBAAPTRANSPORT.DLL claims an
 * accessory interface only if this LANGID 0x0409 string matches exactly. */
#define AA_ACCESSORY_INTERFACE_NAME "Android Accessory Interface"

/* Transport compatibility profile; callers reject values other than 1 and 2. */
static inline int aa_aoa_protocol_reply(unsigned version,unsigned char *reply)
{
 if(version!=1 && version!=2)return -1;
 reply[0]=(unsigned char)version;reply[1]=0;return 2;
}

/* Only the Subaru profile retries a silent GET_PROTOCOL exchange. Once the
 * host starts identification or bulk traffic, leave it in control. */
enum aa_probe_action { AA_WAIT, AA_REPROBE, AA_SWITCH };
struct aa_probe_timer {
 unsigned long generation,expires;
 int armed;
};
static inline int aa_probe_arm(struct aa_probe_timer *t,unsigned long generation,
                               unsigned long now,unsigned long delay)
{
 if(t->armed)return 0; /* Repeated GET_PROTOCOL cannot postpone the deadline. */
 t->generation=generation;t->expires=now+delay;t->armed=1;
 return 1;
}
static inline enum aa_probe_action aa_probe_timeout(const struct aa_probe_timer *t,
 unsigned long generation,unsigned long now,int retry,int online,int identifying,
 int bulk,int retried)
{
 /* A callback already running at detach must not fire for a newly armed host. */
 if(!t->armed || t->generation!=generation || (long)(now-t->expires)<0)return AA_WAIT;
 if(!retry)return online ? AA_SWITCH : AA_WAIT;
 /* A completed EP0 probe proves attachment even before SET_CONFIGURATION. */
 if(identifying || bulk)return AA_WAIT;
 return retried ? AA_SWITCH : AA_REPROBE;
}
