import subprocess,tempfile,os,time,http.client,json,shlex,plistlib,struct,zlib
from pathlib import Path
folder=tempfile.mkdtemp(prefix='aa-web-test-')
diag_folder=tempfile.mkdtemp(prefix='aa-diag-test-')
bridge_folder=tempfile.mkdtemp(prefix='aa-bridge-test-')
open(os.path.join(diag_folder,'car-diag.prev.log'),'w').write('TEST_PREV_LOG_OK\n')
open(os.path.join(bridge_folder,'video.sock.display'),'w').write('800 480 0 32\n')
open(os.path.join(bridge_folder,'video.sock.night'),'w').write('1\n')
open(os.path.join(bridge_folder,'video.sock.btmac'),'w').write('02:11:22:33:44:55\n')
open(os.path.join(bridge_folder,'video.sock.gps'),'w').write('48.85660,2.35220 36 km/h\n')
open(os.path.join(bridge_folder,'video.sock.guidance.fmt'),'w').write('16000 1\n')
web_env={**os.environ,'AA_SETTINGS_DIR':folder,'AA_DIAG_DIR':diag_folder,'AA_BRIDGE_DIR':bridge_folder}
p=subprocess.Popen(shlex.split(os.environ.get('AA_WEB_TEST_COMMAND','/build/aa/web-server-test')),env=web_env,stderr=subprocess.DEVNULL)
def req(method,path,body=None,headers={}):
 c=http.client.HTTPConnection('127.0.0.1',80,timeout=3);c.request(method,path,body,headers);r=c.getresponse();data=r.read();status=r.status;c.close();return status,data

def test_oem_info(command):
 def read_info():
  result=subprocess.run(shlex.split(command),env={**os.environ,'AA_SETTINGS_DIR':folder},
                        capture_output=True,check=True)
  return plistlib.loads(result.stdout),result.stderr
 def chunk(kind,data):
  return struct.pack('>I',len(data))+kind+data+struct.pack('>I',zlib.crc32(kind+data))
 header=struct.pack('>IIBBBBB',256,256,8,2,0,0,0)
 pixels=(b'\0'+bytes([222,33,61])*256)*256
 uploaded=b'\x89PNG\r\n\x1a\n'+chunk(b'IHDR',header)+chunk(b'IDAT',zlib.compress(pixels))+chunk(b'IEND',b'')
 previous, _ = read_info()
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

try:
 for _ in range(30):
  try:assert req('GET','/name')==(200,b'Car');break
  except OSError:time.sleep(.05)
 else:raise AssertionError('HTTP server not ready')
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
 assert req('PUT','/logo.png',b'not PNG')[0]==400
 assert req('PUT','/name','bad\nname')[0]==400
 assert req('PUT','/name','Fiat',{'Origin':'http://other.invalid'})[0]==403
 assert req('GET','/name')==(200,b'Peugeot')
 st,page=req('GET','/')
 assert st==200 and b'lang="en-US"' in page and b'Display and controls' in page
 assert b'<h1>Tarmac</h1>' in page
 assert req('GET','/health')==(200,b'Tarmac settings ready')
 assert b'Live status' in page and b'Vehicle logs' in page
 assert 'Tarmac · Live OBD-II Simulator'.encode() in req('GET','/sim')[1]
 defaults={'sidebar':'left','return_button':True,'touch':True,'fps':30,'theme':'auto','assist_buttons':True,'max_resolution':0,'scale_percent':100,'inset_top':'auto','inset_bottom':'auto','h264_poc2':True,'auto_start':True}
 assert json.loads(req('GET','/options')[1])==defaults
 profile=Path(__file__).resolve().parents[2]/'profiles/subaru-impreza-rs/options.txt'
 assert req('PUT','/options',profile.read_bytes())[0]==200
 assert json.loads(req('GET','/options')[1])==dict(defaults,max_resolution=480,touch=True,assist_buttons=False,auto_start=False)
 assert req('PUT','/options','sidebar=right\nreturn_button=false\ntouch=false\nfps=15\ntheme=night\nassist_buttons=false\nmax_resolution=480\nscale_percent=125\ninset_top=0\ninset_bottom=40\nh264_poc2=0\nauto_start=false')[0]==200
 chosen={'sidebar':'right','return_button':False,'touch':True,'fps':15,'theme':'night','assist_buttons':False,'max_resolution':480,'scale_percent':125,'inset_top':'0','inset_bottom':'40','h264_poc2':False,'auto_start':False}
 assert json.loads(req('GET','/options')[1])==chosen
 assert req('PUT','/options','fps=99')==(400,b'Invalid options')
 assert req('PUT','/options','inset_bottom=900')[0]==400
 assert json.loads(req('GET','/options')[1])==chosen
 # Diagnostic, logs and OTA validation endpoints.
 st,diag_raw=req('GET','/diag');assert st==200
 diag=json.loads(diag_raw)
 assert diag['version'] and diag['build'] and diag['slot']
 assert diag['display']=='800x480 (margins 0x32)'
 assert diag['night_mode']=='night'
 assert diag['bt_mac']=='02:11:22:33:44:55'
 assert diag['gps']=='48.85660,2.35220 36 km/h'
 assert diag['guidance']=='16000 Hz mono'
 assert req('GET','/logs?which=prev')==(200,b'TEST_PREV_LOG_OK\n')
 assert req('POST','/ota',b'not-a-tar-gz')[0]==400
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
 assert req('GET','/logo.png')==(200,logo)
 assert req('PUT','/options','sidebar=bottom')[0]==200
 if os.environ.get('AA_OEM_INFO_TEST_COMMAND'):
  test_oem_info(os.environ['AA_OEM_INFO_TEST_COMMAND'])
 assert json.loads(req('GET','/options')[1])['sidebar']=='bottom'
 assert b'value="bottom"' in req('GET','/')[1]
 assert req('PUT','/options','fps=10\nassist_buttons=false')[0]==200
 assert json.loads(req('GET','/options')[1])['fps']==10
 assert req('POST','/reset')[0]==200
 assert req('GET','/name')==(200,b'Car')
 assert json.loads(req('GET','/options')[1])==defaults
 print('HTTP settings: GET, persistence, upload, validation, origin guard and reset passed')
finally:p.terminate();p.wait()
