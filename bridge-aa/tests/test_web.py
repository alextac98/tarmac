import socket,subprocess,tempfile,os,time,http.client,json,shlex,plistlib,struct,zlib
from pathlib import Path
from concurrent.futures import ThreadPoolExecutor
folder=tempfile.mkdtemp(prefix='aa-web-test-')
diag_folder=tempfile.mkdtemp(prefix='aa-diag-test-')
bridge_folder=tempfile.mkdtemp(prefix='aa-bridge-test-')
open(os.path.join(diag_folder,'car-diag.prev.log'),'w').write('TEST_PREV_LOG_OK\n')
open(os.path.join(bridge_folder,'video.sock.display'),'w').write('800 480 0 32\n')
open(os.path.join(bridge_folder,'video.sock.night'),'w').write('1\n')
open(os.path.join(bridge_folder,'video.sock.btmac'),'w').write('02:11:22:33:44:55\n')
open(os.path.join(bridge_folder,'video.sock.gps'),'w').write('48.85660,2.35220 36 km/h\n')
open(os.path.join(bridge_folder,'video.sock.guidance.fmt'),'w').write('16000 1\n')
web_env={**os.environ,'AA_SETTINGS_DIR':folder,'AA_DIAG_DIR':diag_folder,'AA_BRIDGE_DIR':bridge_folder,
         'AA_LOG_DIR':bridge_folder,'AA_TEST_USB_STATE_DIR':bridge_folder}
for key,value in {'usb_online':'Y','accessory_active':'Y','aoa_completed':'6','aoa_errors':'0','rx_bytes':'0','tx_bytes':'0'}.items():
 Path(bridge_folder,key).write_text(value+'\n')
Path(bridge_folder,'carfluxoid-aa.log').write_text('MTP_READY: PRIVATE\nMTP_CLOSED: disconnect\nMTP_READY: PRIVATE\nMTP_SWITCHED_TO_ACCESSORY: USB endpoints ready\n')
Path(bridge_folder,'carfluxoid-radio.log').write_text('AIRPLAY_READY mac=02:11:22:33:44:55\nCP_RECORD waiting for screen\nCP_RTSP_END reason=closed\nCP_SESSION_END recorded=true video=false view=true record_ms=527\n')
with Path(bridge_folder,'carfluxoid-radio.log').open('a') as radio:
 radio.write('BT_PAIR_REQUEST passkey=PRIVATE\nBT_IAP2_CONNECTED peer=PRIVATE\nBT_WIFI_REQUEST\nBT_WIFI_REPLY_QUEUED password=PRIVATE\n')
Path(bridge_folder,'bluetoothd.log').write_text('bluetoothd[65]: BT_LINK CONNECTED\n'*20 +
 'bluetoothd[65]: BT_LINK AUTH_FAILED 0x05\nbluetoothd[65]: BT_LINK CONNECTED PRIVATE\n')
p=subprocess.Popen(shlex.split(os.environ.get('AA_WEB_TEST_COMMAND','/build/aa/web-server-test')),env=web_env,stderr=subprocess.DEVNULL)
def req(method,path,body=None,headers={}):
 c=http.client.HTTPConnection('127.0.0.1',80,timeout=3);c.request(method,path,body,headers);r=c.getresponse();data=r.read();status=r.status;c.close();return status,data

def test_oem_info(command):
 video=Path(bridge_folder)/'video.sock'
 def read_info(delay=""):
  result=subprocess.run(shlex.split(command),env={**os.environ,'AA_SETTINGS_DIR':folder,'AA_VIDEO_SOCKET':str(video),'AA_MEDIA_OUTPUT_LATENCY_MS':delay},
                        capture_output=True,check=True)
  return plistlib.loads(result.stdout),result.stderr
 def chunk(kind,data):
  return struct.pack('>I',len(data))+kind+data+struct.pack('>I',zlib.crc32(kind+data))
 header=struct.pack('>IIBBBBB',256,256,8,2,0,0,0)
 pixels=(b'\0'+bytes([222,33,61])*256)*256
 uploaded=b'\x89PNG\r\n\x1a\n'+chunk(b'IHDR',header)+chunk(b'IDAT',zlib.compress(pixels))+chunk(b'IEND',b'')
 previous, _ = read_info()
 # Report only calibrated downstream latency. No extra playout timer.
 for delay,us in [("",0),("75",75000),("-1",0),("1001",0),("bad",0)]:
  info,_=read_info(delay)
  media=[f for f in info['audioLatencies'] if f.get('audioType')=='media']
  assert {f['type']:f['outputLatencyMicros'] for f in media}=={100:us,102:us}
  assert all(f['outputLatencyMicros']==0 for f in info['audioLatencies'] if f not in media)
 # Rehearse both music offers on the serialized CarPlay /info response.
 assert any(f['type']==102 and f['audioOutputFormats']==1<<23 for f in previous['audioFormats'])
 assert req('PUT','/options','sidebar=bottom\npcm_music=true')[0]==200
 pcm,_=read_info()
 assert all(f['type']!=102 for f in pcm['audioFormats']+pcm['audioLatencies'])
 assert any(f['type']==100 and f['audioType']=='media' and f['audioOutputFormats']==1<<15 for f in pcm['audioFormats'])
 for key in ('audioFormats','audioLatencies'):
  assert [f for f in previous[key] if f['type']!=102]==pcm[key]
 # Both switches are independent. Only the two telephony masks may change.
 calls_path='/options?field=pcm_calls'
 pcm_mask=(1<<4)|(1<<6)|(1<<8)
 automatic=pcm_mask|(1<<28)|(1<<29)
 assert req('PUT',calls_path,'true')[0]==200
 for base in (pcm,previous):
  if base is previous:
   assert req('PUT','/options','sidebar=bottom')[0]==200
  calls,_=read_info()
  assert calls['firmwareRevision']!=base['firmwareRevision']
  fmt,=[f for f in base['audioFormats'] if f['type']==100 and f['audioType']=='telephony']
  assert fmt['audioInputFormats']==fmt['audioOutputFormats']==automatic
  expected=dict(fmt,audioInputFormats=pcm_mask,audioOutputFormats=pcm_mask)
  assert calls['audioFormats']==[expected if f==fmt else f for f in base['audioFormats']]
  assert calls['audioLatencies']==base['audioLatencies']
 assert req('PUT',calls_path,'false')[0]==200
 restored,_=read_info()
 assert restored['audioFormats']==previous['audioFormats']
 assert restored['firmwareRevision']==previous['firmwareRevision']
 assert req('PUT','/options?field=voice_calls','true')[0]==200
 voice,_=read_info()
 assert voice['audioFormats']==previous['audioFormats']
 assert voice['firmwareRevision']==previous['firmwareRevision']
 assert req('PUT','/options?field=voice_calls','false')[0]==200
 print('CarPlay binary /info limits PCM to both call directions independently of music')
 assert req('PUT','/logo.png',uploaded)[0]==200
 assert req('GET','/logo.png')==(200,uploaded)
 current, journal=read_info()
 assert b'source=custom' in journal
 assert current['oemIconLabel']=='Peugeot'
 assert current['oemIconVisible'] is True
 assert 'oemIcon' not in current
 assert current['firmwareRevision'].startswith('Tarmac-')
 assert current['firmwareRevision']!=previous['firmwareRevision']
 assert [(i['widthPixels'],i['heightPixels']) for i in current['oemIcons']]==[(120,120),(180,180),(256,256)]
 for icon, old in zip(current['oemIcons'],previous['oemIcons'],strict=True):
  assert icon['prerendered'] is True
  assert isinstance(icon['imageData'],bytes) and icon['imageData'].startswith(b'\x89PNG\r\n\x1a\n')
  assert icon['imageData']!=old['imageData']
 print('Web upload reaches CarPlay binary /info with all three custom PNGs')
 # Check the actual binary plist sent to the phone. Touch stays in the
 # original coordinates even when the display has a narrower view area.
 video.with_suffix('.sock.display').write_text('1920 1080 926 0\n')
 info,_=read_info()
 display,=info['displays']
 assert (display['widthPixels'],display['heightPixels'],display['initialViewArea'])==(1920,1080,0)
 view,=display['viewAreas']
 assert (view['originXPixels'],view['originYPixels'],view['widthPixels'],view['heightPixels'])==(464,0,992,1080)
 touch=next(dev for dev in info['hidDevices'] if dev['name']=='Bridge touchscreen')
 assert touch['displayUUID']==display['uuid']
 # Reports use array indices. Value 3 on the media device is play/pause,
 # while value 3 on the separate telephony device is hang-up.
 media=next(dev for dev in info['hidDevices'] if dev['name']=='Bridge media buttons')
 phone=next(dev for dev in info['hidDevices'] if dev['name']=='Bridge call controls')
 assert media['uuid']!=phone['uuid']
 assert media['displayUUID']==phone['displayUUID']==display['uuid']
 assert bytes.fromhex('050c 0a0000 0ab000 0ab100 0acd00') in media['hidDescriptor']
 assert bytes.fromhex('050b 0900 0920 0921 0926') in phone['hidDescriptor']
 for axis,maximum in [(0x30,1919),(0x31,1079)]:
  assert bytes([0x09,axis,0x15,0,0x26])+struct.pack('<H',maximum) in touch['hidDescriptor']
 print('CarPlay binary /info advertises the Subaru view area and full touch canvas')
 night=video.with_suffix('.sock.night')
 assert info['nightMode'] is True
 night.write_text('0\n')
 assert read_info()[0]['nightMode'] is False
 # The dashboard's sunset schedule must never change the receiver's /info.
 gps=Path(bridge_folder,'video.sock.gps.json')
 gps.write_text(json.dumps(dict(lat=47.61,lon=-122.33,ts=int(time.time()),gps_utc=1797559200)))
 assert req('PUT','/dashboard-solar','true')[0]==200
 diag=json.loads(req('GET','/diag')[1])
 assert diag['solar']=='active' and diag['dashboard_mode']=='night'
 assert diag['requested_mode']==diag['night_mode']=='day'
 public=req('GET','/api/display')[1]
 assert json.loads(public)['dashboard_mode']=='night'
 assert not {'gps','gps_carplay','bt_mac'}.intersection(json.loads(public))
 assert b'47.61' not in public and b'-122.33' not in public
 assert read_info()[0]['nightMode'] is False
 report=req('GET','/logs?which=connection')[1]
 assert b'requested=day dashboard=night solar=active' in report
 assert b'47.61' not in report and b'-122.33' not in report
 night.unlink()
 assert 'nightMode' not in read_info()[0]
 for theme in ('night','day'):
  assert req('PUT','/options','sidebar=bottom\ntheme='+theme)[0]==200
  assert read_info()[0]['nightMode'] is (theme=='night')
  diag=json.loads(req('GET','/diag')[1])
  assert diag['night_mode']=='unknown' and diag['requested_mode']==theme
  assert diag['dashboard_mode']=='night'
 gps.unlink()
 assert req('PUT','/options','sidebar=bottom')[0]==200
 print('CarPlay binary /info follows the radio, omits unknown readings and honors manual themes')

try:
 for _ in range(30):
  try:assert req('GET','/name')==(200,b'Tarmac');break
  except OSError:time.sleep(.05)
 else:raise AssertionError('HTTP server not ready')
 Path(folder,'name.txt').write_text('Car\n')
 assert req('GET','/name')==(200,b'Tarmac')
 Path(folder,'name.txt').write_text('My Radio')
 assert req('GET','/name')==(200,b'My Radio')
 assert req('PUT','/name','Car')[0]==200 and req('GET','/name')==(200,b'Car')
 assert req('PUT','/name','Peugeot')[0]==200
 assert req('GET','/name')==(200,b'Peugeot')
 logo=open('/input/bridge-aa/carplay-rx/assets/car.png','rb').read()
 assert req('PUT','/logo.png',logo)[0]==200
 assert req('GET','/logo.png')==(200,logo)
 # Regression: RV32 metadata ABI crashed when the directory already existed.
 for _ in range(3):
  assert req('PUT','/name','Peugeot')[0]==200
  assert req('PUT','/logo.png',logo)[0]==200
  assert req('GET','/logo.png')==(200,logo)
 # Dashboard icon selection preserves the previous upload. A new phone
 # upload takes priority even if a preset was selected on the car display.
 choice=Path(folder,'app-icon.txt')
 for preset in ['day','night']:
  choice.write_text(preset)
  expected=Path('/input/bridge-aa/carplay-rx/assets',preset+'-icon.png').read_bytes()
  assert req('GET','/logo.png')==(200,expected)
  assert Path(folder,'logo.png').read_bytes()==logo
 choice.write_text('upload')
 assert req('GET','/logo.png')==(200,logo)
 choice.write_text('night')
 assert req('PUT','/logo.png',b'not PNG')[0]==400
 assert choice.read_text()=='night'
 assert req('PUT','/logo.png',logo)[0]==200
 assert not choice.exists() and req('GET','/logo.png')==(200,logo)
 assert req('PUT','/name','bad\nname')[0]==400
 assert req('PUT','/name','Fiat',{'Origin':'http://other.invalid'})[0]==403
 assert req('GET','/name')==(200,b'Peugeot')
 st,page=req('GET','/')
 assert st==200 and b'lang="en-US"' in page and b'Display and controls' in page
 assert b'TARMAC' in page and b'href="/owner.css"' in page
 assert b'Sign out' in page and b'"/session"' in page
 assert b'href="/pair"' in page and b'"/api/display"' in page
 assert b'http://' not in page and b'https://' not in page
 for destination in (b'carplay',b'display',b'access',b'help',b'updates'):
  assert b'href="#'+destination+b'"' in page
 assert b'Where I parked' in page and b'"/api/parking"' in page
 assert json.loads(req('GET','/api/names')[1])==dict(bluetooth='Tarmac',wifi='Tarmac')
 assert req('PUT','/api/names','wifi=Travel 2')[0]==200
 assert req('PUT','/api/names','bluetooth=My-Car')[0]==200
 for bad in ['../wifi=test','app=test','wifi=','bluetooth=bad/name','wifi=x\nssid=evil','wifi='+'a'*33]:
  assert req('PUT','/api/names',bad)[0]==400
 assert json.loads(req('GET','/api/names')[1])==dict(bluetooth='My-Car',wifi='Travel 2')
 assert req('DELETE','/session')[0]==404
 assert req('GET','/owner.css')[0]==200
 assert req('GET','/health',headers={'Host':'127.0.0.1:8080'})==(200,b'Tarmac settings ready')
 assert req('GET','/health',headers={'Host':'127.0.0.1.evil.invalid:8080'})[0]==403
 assert req('GET','/health')==(200,b'Tarmac settings ready')
 assert b'Live status' in page and b'Vehicle logs' in page
 assert b'Restart video' in page and b'Apply touch setting' in page
 assert b'value="touch-visible"' in page and b'id="touch_trim"' in page
 assert b'Calibrate touch' in page and b'Cancel calibration' in page and b'Clear calibration' in page
 status_file=Path(bridge_folder,'video.sock.calibration')
 assert json.loads(req('GET','/api/calibration')[1])['state']=='offline'
 status_file.write_text('second 1\n')
 display_file=Path(bridge_folder,'video.sock.display')
 display_file.write_text('1920 1080 926 0 800 450\n')
 assert json.loads(req('GET','/api/calibration')[1])==dict(state='second',saved=True,canvas=[1920,1080],visible=[994,1080],input=[800,450])
 status_file.write_text('PRIVATE 1\n')
 assert b'PRIVATE' not in req('GET','/api/calibration')[1]
 display_file.write_text('800 480 0 32\n')
 control=Path(bridge_folder,'video.sock.control')
 assert req('POST','/api/projection','restart-video')[0]==503
 with socket.socket(socket.AF_UNIX,socket.SOCK_DGRAM) as bridge:
  bridge.bind(str(control))
  bridge.settimeout(2)
  assert req('POST','/api/projection',b'\x01')[0]==400
  assert req('POST','/api/projection','restart-video',{'Origin':'http://evil.invalid'})[0]==403
  assert req('GET','/api/projection')[0]==404
  assert req('POST','/api/projection','refresh-picture')[0]==503
  stream=Path(bridge_folder,'video.sock.streaming')
  stream.touch()
  assert req('POST','/api/projection','refresh-picture')[0]==202
  assert bridge.recv(128)==bytes([19])
  stream.unlink()
  for cmd,code in [('restart-video',11),('touch-auto',12),('touch-grid',13),('touch-video',14),
                   ('calibrate-start',16),('calibrate-cancel',17),('calibrate-clear',18)]:
   assert req('POST','/api/projection',cmd)[0]==202
   assert bridge.recv(128)==bytes([code])
  for invalid in ('', '101', '-101', '1.5', '0\n', '0:11', '65536'):
   assert req('POST','/api/projection','touch-visible:'+invalid)[0]==400
  for trim in (-100,-12,0,15,100):
   assert req('POST','/api/projection',f'touch-visible:{trim}')[0]==202
   assert bridge.recv(128)==bytes([15,100+trim])
 control.unlink()
 assert 'Tarmac · Live OBD-II Simulator'.encode() in req('GET','/sim')[1]
 defaults={'sidebar':'left','return_button':True,'touch':True,'fps':30,'theme':'auto','dashboard_solar':False,'dashboard_season':'auto','assist_buttons':True,'max_resolution':0,'scale_percent':100,'inset_top':'auto','inset_bottom':'auto','h264_poc2':True,'auto_start':True,'pcm_music':False,'pcm_calls':False,'voice_calls':False,'phone_play_pause':True,'motion_lock':True}
 assert json.loads(req('GET','/options')[1])==defaults
 # Separate layouts must not leak into global defaults or a different touch grid.
 layout=Path(folder,'layout-v1-800-480-0-32-800-450.txt')
 layout.write_text('sidebar=right\nscale_percent=115\ninset_top=17\ninset_bottom=auto\n')
 assert 'layout_id' not in json.loads(req('GET','/options')[1])
 display_file.write_text('800 480 0 32 800 450\n')
 assert json.loads(req('GET','/options')[1])['layout_id']==layout.name
 assert json.loads(req('GET','/options')[1])==dict(defaults,layout_id=layout.name,sidebar='right',scale_percent=115,inset_top='17')
 # The screen may change after the browser's last GET, e.g. during a logo upload.
 form='/options?layout='+layout.name
 assert req('PUT','/options?layout=shared','sidebar=bottom')[0]==409
 assert req('PUT',form,'sidebar=bottom\nscale_percent=125\ninset_top=17\nfps=20')[0]==200
 assert json.loads(req('GET','/options')[1])==dict(defaults,layout_id=layout.name,sidebar='bottom',scale_percent=125,inset_top='17',fps=20)
 display_file.write_text('800 480 0 32\n')
 assert req('PUT',form,'sidebar=right\nfps=30')[0]==409
 assert json.loads(req('GET','/options')[1])==dict(defaults,fps=20)
 layout.unlink()
 # The loopback service is behind the supervisor's private-route check.
 gps=Path(bridge_folder,'video.sock.gps.json')
 for invalid in [dict(lat=0,lon=0),dict(lat=122,lon=-55),dict(lat=40,lon=1,gps_age_s=14)]:
  gps.write_text(json.dumps(invalid))
  assert json.loads(req('GET','/api/parking')[1]) is None
 marker=Path(bridge_folder,'private-drive')
 marker.touch()
 gps.write_text(json.dumps(dict(lat=47.61,lon=-122.33,speed_kmh=12,gps_age_s=2)))
 position=json.loads(req('GET','/api/parking')[1])
 assert position['lat']==47.61 and position['lon']==-122.33 and 2<=position['age']<=12
 assert b'47.61' not in req('GET','/api/display')[1]
 def wait_snapshot(test):
  for _ in range(50):
   snapshot=Path(bridge_folder,'obd.json')
   if snapshot.is_file() and test(json.loads(snapshot.read_text())): return
   time.sleep(.05)
  raise AssertionError('trip worker did not update')
 motion=Path(bridge_folder,'video.sock.vehicle-moving')
 wait_snapshot(lambda s:s.get('gps') and not s.get('active_trip') and motion.exists())
 marker.unlink()
 wait_snapshot(lambda s:s.get('active_trip') and not s['connected'])
 marker.touch()
 wait_snapshot(lambda s:not s.get('active_trip'))
 assert json.loads(req('GET','/api/trips')[1])==[]
 gps.write_text(json.dumps(dict(lat=47.61,lon=-122.33,speed_kmh=0.4,gps_age_s=0)))
 wait_snapshot(lambda s:s.get('gps',{}).get('speed_kmh')==0.4 and not motion.exists())
 os.utime(gps,(time.time()-30,)*2)
 assert json.loads(req('GET','/api/parking')[1]) is None
 gps.unlink()
 marker.unlink()
 # Closing a simulator tab without stopping must not leave the car moving.
 sim='/api/obd/sim'
 assert req('POST',sim,'{"rpm":2200,"speed_kmh":60}')[0]==200
 wait_snapshot(lambda s:s['transport']=='sim' and s.get('speed_kmh')==60)
 time.sleep(15)
 wait_snapshot(lambda s:not s['connected'] and not s.get('speed_kmh') and not motion.exists())
 assert not json.loads(req('GET','/api/obd/live')[1]).get('active_trip')
 assert json.loads(req('GET','/api/trips')[1])==[]
 assert req('POST',sim,'{"rpm":800}')[0]==200
 assert not json.loads(req('GET','/api/obd/live')[1]).get('speed_kmh')
 assert json.loads(req('POST','/api/obd/uds/scan')[1])['transport']=='sim'
 assert not json.loads(req('POST',sim+'/stop')[1])['connected']
 assert req('POST',sim,'{"speed_kmh":0}')[0]==200
 marker.touch()
 gps.write_text(json.dumps(dict(lat=47.61,lon=-122.33,speed_kmh=2,gps_age_s=0)))
 wait_snapshot(lambda s:s['transport']!='sim' and motion.exists())
 assert req('POST',sim,'{"speed_kmh":0}')[0]==400
 lock='/api/motion-lock'
 lock_file=Path(folder,'motion-lock.txt')
 assert b'id="motion_lock"' in page and lock.encode() in page
 assert req('PUT','/options','motion_lock=false')[0]==400
 assert req('PUT','/options?field=motion_lock','false')[0]==400
 assert req('PUT',lock,'false',{'Origin':'http://other.invalid'})[0]==403
 for bad in ('0','off','false\n',''):
  assert req('PUT',lock,bad)[0]==400
 assert not lock_file.exists()
 assert req('PUT',lock,'false')[0]==200
 assert lock_file.read_text()=='false'
 assert req('POST',sim,'{"speed_kmh":0}')[0]==200
 wait_snapshot(lambda s:s['transport']=='sim' and motion.exists())
 assert req('PUT',lock,'true')[0]==200
 wait_snapshot(lambda s:s['transport']!='sim' and motion.exists())
 gps.unlink()
 wait_snapshot(lambda s:not motion.exists())
 marker.unlink()
 profile=Path(__file__).resolve().parents[2]/'profiles/subaru-impreza-rs/options.txt'
 assert req('PUT','/options',profile.read_bytes())[0]==200
 assert json.loads(req('GET','/options')[1])==dict(defaults,max_resolution=480,touch=True,assist_buttons=False,auto_start=False)
 # The previous OS rejects the entire options file on any unknown key.
 calls_path='/options?field=pcm_calls'
 assert b'id="pcm_calls"' in page and calls_path.encode() in page
 assert req('PUT',calls_path,'true',{'Origin':'http://other.invalid'})[0]==403
 assert req('PUT',calls_path,'yes')[0]==400
 assert req('PUT','/options','pcm_calls=true')[0]==400
 assert not Path(folder,'pcm-calls.txt').exists()
 voice_path='/options?field=voice_calls'
 assert b'id="voice_calls"' in page and voice_path.encode() in page
 assert req('PUT',voice_path,'true',{'Origin':'http://other.invalid'})[0]==403
 assert req('PUT',voice_path,'yes')[0]==400
 assert req('PUT','/options','voice_calls=true')[0]==400
 assert not Path(folder,'voice-calls.txt').exists()
 season_path='/options?field=dashboard_season'
 assert b'id="dashboard_season"' in page and season_path.encode() in page
 for bad in ('yes','true','autumn','winter\n','spring\nfoo=bar'):
  assert req('PUT',season_path,bad)[0]==400
 assert req('PUT','/options','dashboard_season=winter')[0]==400
 season_file=Path(folder,'dashboard-season.txt')
 assert not season_file.exists()
 season_file.write_text('invalid')
 assert json.loads(req('GET','/options')[1])['dashboard_season']=='auto'
 for season in ('winter','spring','summer','auto','fall'):
  assert req('PUT',season_path,season)[0]==200
  assert season_file.read_text()==season
  assert Path(folder,'options.txt').read_bytes()==profile.read_bytes()
  assert json.loads(req('GET','/options')[1])['dashboard_season']==season
 for enabled in ('true','false','true'):
  assert req('PUT',voice_path,enabled)[0]==200
  assert Path(folder,'voice-calls.txt').read_text()==enabled
  assert json.loads(req('GET','/options')[1])['voice_calls']==(enabled=='true')
  assert req('PUT','/dashboard-solar',enabled)[0]==200
  assert req('PUT',calls_path,enabled)[0]==200
  assert Path(folder,'options.txt').read_bytes()==profile.read_bytes()
  assert Path(folder,'dashboard-solar.txt').read_text()==enabled
  assert Path(folder,'pcm-calls.txt').read_text()==enabled
  assert json.loads(req('GET','/options')[1])['pcm_calls']==(enabled=='true')
  assert json.loads(req('GET','/options')[1])['dashboard_solar']==(enabled=='true')
 for enabled in ('false','true','false'):
  assert req('PUT','/options?field=phone_play_pause',enabled)[0]==200
  assert Path(folder,'options.txt').read_bytes()==profile.read_bytes()
  assert Path(folder,'phone-play-pause.txt').read_text()==enabled
  assert json.loads(req('GET','/options')[1])['phone_play_pause']==(enabled=='true')
 assert req('PUT','/options','sidebar=right\nreturn_button=false\ntouch=false\nfps=15\ntheme=night\nassist_buttons=false\nmax_resolution=480\nscale_percent=125\ninset_top=0\ninset_bottom=40\nh264_poc2=0\nauto_start=false\npcm_music=true')[0]==200
 assert req('PUT',lock,'false')[0]==200
 chosen={'sidebar':'right','return_button':False,'touch':True,'fps':15,'theme':'night','dashboard_solar':True,'dashboard_season':'fall','assist_buttons':False,'max_resolution':480,'scale_percent':125,'inset_top':'0','inset_bottom':'40','h264_poc2':False,'auto_start':False,'pcm_music':True,'pcm_calls':True,'voice_calls':True,'phone_play_pause':False,'motion_lock':False}
 assert json.loads(req('GET','/options')[1])==chosen
 assert b'id="phone_play_pause"' in page and b'/options?field=phone_play_pause' in page
 assert b'phone_play_pause=' not in page
 assert req('PUT','/options?field=phone_play_pause','maybe')[0]==400
 assert req('PUT','/options','phone_play_pause=false')[0]==400
 assert b'id="dashboard_solar"' in page and b'Sunset to sunrise' in page
 assert req('PUT','/dashboard-solar','yes')[0]==400
 assert req('PUT','/options','dashboard_solar=true')[0]==400
 assert req('PUT','/options','theme=solar')[0]==400
 assert req('PUT','/options','fps=99')==(400,b'Invalid options')
 assert req('PUT','/options','inset_bottom=900')[0]==400
 assert json.loads(req('GET','/options')[1])==chosen
 # Private settings and diagnostics. Maintenance belongs to the supervisor.
 st,diag_raw=req('GET','/diag');assert st==200
 diag=json.loads(diag_raw)
 assert diag['version'] and diag['build'] and diag['slot']
 assert diag['display']=='800x480 (margins 0x32)'
 assert diag['night_mode']=='night'
 assert diag['solar']=='waiting' and diag['dashboard_mode']=='night'
 assert diag['dashboard_season']=='fall'
 assert diag['theme']=='night' and diag['requested_mode']=='night'
 assert diag['bt_mac']=='02:11:22:33:44:55'
 assert diag['gps']=='48.85660,2.35220 36 km/h'
 assert diag['guidance']=='16000 Hz mono'
 public=json.loads(req('GET','/api/display')[1])
 assert public.keys()==diag.keys()-{'gps','gps_carplay','bt_mac'}
 for key in ('display','night_mode','theme','requested_mode','dashboard_mode','dashboard_season','solar','guidance'):
  assert public[key]==diag[key]
 assert b'CarPlay setup' in page and b'Streaming CarPlay video' in page
 def projection():
  state=json.loads(req('GET','/diag')[1])
  return [key for key in ('carplay_connecting','carplay_active','airplay_connecting','airplay_active') if state[key]]
 assert projection()==[]
 stream=Path(bridge_folder,'video.sock.streaming')
 def media():return json.loads(req('GET','/api/media')[1])
 rate=Path(bridge_folder,'video.sock.rate')
 sample=dict(ms=2020,phone=60,sent=60,acked=59,full_ms=40,bytes=512000,fps=30,peak_tenths=297,
             audio=True,codec=2,hz=48000,channels=2,underflows=0,stalls=1)
 rate.write_text(json.dumps(sample))
 assert media() is None
 stream.touch()
 assert media()==sample
 voice=dict(sample,codec=3,hz=24000,channels=1)
 rate.write_text(json.dumps(voice))
 assert media()==voice and b'"Opus"' in page
 os.utime(rate,(1,1))
 assert media() is None
 for bad in [dict(sample,ms=0),dict(sample,codec=9),dict(sample,private="PRIVATE")]:
  rate.write_text(json.dumps(bad))
  assert media() is None
 stream.unlink()
 rate.unlink()
 for suffix,mode in [('touch','carplay'),('airplay','airplay')]:
  marker=Path(bridge_folder,'video.sock.'+suffix)
  marker.touch()
  assert projection()==[mode+'_connecting']
  stream.touch()
  assert projection()==[mode+'_active']
  marker.unlink()
  assert projection()==[]
  stream.unlink()
 assert req('GET','/logs?which=prev')==(200,b'TEST_PREV_LOG_OK\n')
 assert b'Download report' in page and b'value="connection"' in page
 def connection():
  status,data=req('GET','/logs?which=connection')
  assert status==200 and b'Current boot' in data and b'Previous boot' not in data
  assert all(secret not in data for secret in (b'48.85660',b'02:11:',b'PRIVATE',b'TEST_PREV_LOG_OK'))
  return data
 report=connection()
 assert b'pcm_music=true pcm_calls=true' in report
 assert b'voice_calls=true' in report
 assert b'Appearance radio=night theme=night requested=night' in report
 assert b'phone_play_pause=false' in report
 assert b'No Android Auto bulk traffic' in report and b'aoa_completed=6' in report
 assert b'MTP_READY -> MTP_CLOSED -> MTP_READY -> MTP_SWITCHED_TO_ACCESSORY' in report
 assert b'CP_RTSP_END reason=closed' in report and b'record_ms=527' in report
 assert b'BT_PAIR_REQUEST -> BT_IAP2_CONNECTED -> BT_WIFI_REQUEST -> BT_WIFI_REPLY_QUEUED' in report
 assert b'Bluetooth Classic (BlueZ): '+b'CONNECTED -> '*11+b'AUTH_FAILED 0x05\n' in report
 Path(bridge_folder,'rx_bytes').write_text('1248\n')
 Path(bridge_folder,'session.log').write_text('1 TLS_OK\n2 SERVICES bt=PRIVATE\n3 AA_TOUCH_DISPLAY input=800x450 canvas=1920x1080\n')
 report=connection()
 assert b'rx_bytes=1248' in report and b'AA_TOUCH_DISPLAY input=800x450 canvas=1920x1080' in report
 assert b'No Android Auto bulk traffic' not in report
 Path(bridge_folder,'session.log').write_text('4 VIDEO_FOCUS_ACK delay_ms=18\n')
 assert b'VIDEO_FOCUS_ACK delay_ms=18' in connection()
 tail=b'x'*(128*1024-5)+b'LAST\n'
 Path(diag_folder,'car-diag.log').write_bytes(b'old data'+tail)
 assert req('GET','/logs?which=current')==(200,tail)
 assert b'href="/maintenance"' in page and b'/api/update/status' in page
 assert b'/ota' not in page and b'ota_file' not in page
 assert req('POST','/ota',b'not-a-tar-gz')[0]==404
 assert req('POST','/ota',b'\x1f\x8b' + b'x' * 200)[0]==404
 assert req('GET','/api/update/status')[0]==404
 assert req('GET','/maintenance')[0]==404
 assert req('GET','/diag',headers={'Host':'outside.invalid'})[0]==403
 assert req('POST','/ota',b'not-a-tar-gz',{'Origin':'http://evil.invalid'})[0]==403
 # A server restart must reload the stored options and logo.
 p.terminate();p.wait()
 p=subprocess.Popen(shlex.split(os.environ.get('AA_WEB_TEST_COMMAND','/build/aa/web-server-test')),env=web_env,stderr=subprocess.DEVNULL)
 for _ in range(50):
  try:
   assert json.loads(req('GET','/options')[1])==chosen
   break
  except OSError:time.sleep(.05)
 else:raise AssertionError('restarted server not ready')
 assert b'VIDEO_FOCUS_ACK delay_ms=18' in connection()
 assert req('GET','/logo.png')==(200,logo)
 assert req('PUT','/dashboard-solar','false')[0]==200
 assert req('PUT',calls_path,'false')[0]==200
 assert req('PUT','/options','sidebar=bottom')[0]==200
 if os.environ.get('AA_OEM_INFO_TEST_COMMAND'):
  test_oem_info(os.environ['AA_OEM_INFO_TEST_COMMAND'])
 assert json.loads(req('GET','/options')[1])['sidebar']=='bottom'
 assert b'value="bottom"' in req('GET','/')[1]
 assert req('PUT','/options','fps=10\nassist_buttons=false')[0]==200
 assert json.loads(req('GET','/options')[1])['fps']==10
 # Concurrent browser requests cannot replace each other's staging files.
 with ThreadPoolExecutor(max_workers=4) as pool:
  names=[f'Tarmac {i}' for i in range(12)]
  assert all(st==200 for st,_ in pool.map(lambda name: req('PUT','/name',name),names))
 assert req('GET','/name')[1].decode() in names
 assert req('PUT',calls_path,'true')[0]==200
 choice.write_text('day')
 display_file.write_text('800 480 0 32 800 450\n')
 layout.write_text('sidebar=right\n')
 other=Path(folder,'layout-v1-800-480-0-0-800-450.txt')
 other.write_text('sidebar=bottom\n')
 assert req('POST','/reset')[0]==200
 assert not choice.exists() and not layout.exists() and not Path(folder,'logo.png').exists()
 assert other.read_text()=='sidebar=bottom\n'
 assert Path(folder,'wifi-name.txt').read_text().strip()=='Travel 2'
 assert not Path(folder,'dashboard-solar.txt').exists()
 assert not Path(folder,'dashboard-season.txt').exists()
 assert not Path(folder,'pcm-calls.txt').exists()
 assert not Path(folder,'voice-calls.txt').exists()
 assert not Path(folder,'phone-play-pause.txt').exists()
 assert not lock_file.exists()
 assert req('GET','/name')==(200,b'Tarmac')
 if os.environ.get('AA_OEM_INFO_TEST_COMMAND'):
  result=subprocess.run(shlex.split(os.environ['AA_OEM_INFO_TEST_COMMAND']),env=web_env,capture_output=True,check=True)
  info=plistlib.loads(result.stdout)
  assert info['oemIconLabel']=='Tarmac' and len(info['oemIcons'])==3
 assert json.loads(req('GET','/options')[1])==defaults
 print('HTTP settings: GET, persistence, upload, validation, origin guard and reset passed')
finally:p.terminate();p.wait()
