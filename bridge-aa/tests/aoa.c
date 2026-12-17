#include "../kernel/aa_aoa.h"
#include <assert.h>
#include <stdio.h>
#include <string.h>
/* Replay the parked Subaru bench matrix against the real kernel header.
 * All lengths for indices 0..8, then all indices at zero length. */
static void check_send_string(void){
 unsigned checks=0;
 for(unsigned i=0;i<=8;i++){
  for(unsigned len=0;len<=65535;len++){
   int expected=i<6 && len<=256 && (len!=0 || i==4) ? (int)len : -1;
   assert(aa_aoa_length(0x40,52,0,i,len)==expected);
   assert(aa_aoa_length(0x40,52,1,i,len)<0);
   assert(aa_aoa_length(0xc0,52,0,i,len)<0);
   checks+=3;
  }
 }
 for(unsigned i=0;i<=65535;i++){
  assert(aa_aoa_length(0x40,52,0,i,0)==(i==4 ? 0 : -1));
  checks++;
 }
 assert(checks==1835008);
 printf("AOA SEND_STRING: %u request checks passed\n",checks);
 for(unsigned type=0;type<=255;type++)
  assert(aa_aoa_length(type,52,0,4,0)==(type==0x40 ? 0 : -1));
}

int main(void){
 check_send_string();
 /* The Subaru answered both GET_PROTOCOL probes, with no ID strings or
  * bulk data. Retry MTP once, then offer the accessory directly. */
 struct aa_probe_timer t={0};
 assert(aa_probe_arm(&t,7,100,12));
 assert(!aa_probe_arm(&t,7,110,12));
 assert(aa_probe_timeout(&t,7,111,1,0,0,0,0)==AA_WAIT);
 /* A silent probe is actionable before SET_CONFIGURATION. A reset
  * invalidates even a timer already dispatched for the old host. */
 assert(aa_probe_timeout(&t,7,112,1,0,0,0,0)==AA_REPROBE);
 assert(aa_probe_timeout(&t,7,112,1,1,0,0,0)==AA_REPROBE);
 assert(aa_probe_timeout(&t,8,112,1,1,0,0,0)==AA_WAIT);
 t.armed=0;
 assert(aa_probe_timeout(&t,7,112,1,0,0,0,0)==AA_WAIT);
 assert(aa_probe_arm(&t,8,113,12));
 assert(aa_probe_timeout(&t,8,114,1,0,0,0,1)==AA_WAIT);
 assert(aa_probe_timeout(&t,8,125,1,0,0,0,1)==AA_SWITCH);
 assert(aa_probe_timeout(&t,8,125,1,1,0,0,1)==AA_SWITCH);
 assert(aa_probe_timeout(&t,8,125,0,0,0,0,0)==AA_WAIT);
 assert(aa_probe_timeout(&t,8,125,0,1,0,0,0)==AA_SWITCH);
 for(int retried=0;retried<=1;retried++){
  assert(aa_probe_timeout(&t,8,125,1,0,1,0,retried)==AA_WAIT);
  assert(aa_probe_timeout(&t,8,125,1,1,0,1,retried)==AA_WAIT);
 }
 assert(aa_aoa_length(0xc0,51,0,0,2)==2);
 assert(aa_aoa_length(0x40,51,0,0,2)<0);
 assert(aa_aoa_length(0xc1,51,0,0,2)<0);
 assert(aa_aoa_length(0xc0,51,0,0,1)<0);
 for(unsigned i=0;i<6;i++)assert(aa_aoa_length(0x40,52,0,i,256)==256);
 assert(aa_aoa_length(0x40,52,0,6,1)<0);
 assert(aa_aoa_length(0x40,52,0,0,257)<0);
 assert(aa_aoa_length(0x40,52,0,0,0)<0);
 assert(aa_aoa_length(0x40,53,0,0,0)==0);
 assert(aa_aoa_length(0x40,53,1,0,0)<0);
 assert(aa_aoa_length(0x40,53,0,1,0)<0);
 assert(aa_aoa_length(0x40,53,0,0,1)<0);
 unsigned char reply[2]={0xff,0xff};
 assert(aa_aoa_protocol_reply(1,reply)==2 && reply[0]==1 && reply[1]==0);
 assert(aa_aoa_protocol_reply(2,reply)==2 && reply[0]==2 && reply[1]==0);
 assert(aa_aoa_protocol_reply(0,reply)<0);
 assert(aa_aoa_protocol_reply(3,reply)<0);
 assert(aa_aoa_length(0x40,58,0,0,0)==0);
 assert(aa_aoa_length(0x40,58,1,0,0)<0);
 assert(aa_aoa_length(0xc0,58,0,0,0)<0);
 assert(aa_aoa_length(0x40,58,0,1,0)<0);
 assert(aa_aoa_length(0x40,58,0,0,1)<0);
 for(unsigned request=54;request<=57;request++)assert(aa_aoa_length(0x40,request,0,0,0)<0);
 assert(!strcmp(AA_ACCESSORY_INTERFACE_NAME,"Android Accessory Interface"));
 puts("AOA request directions, recipient, bounds, start validation and interface name: PASS");
}
