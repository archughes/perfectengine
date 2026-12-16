#!/usr/bin/env python3
import argparse,csv,json,os,platform,subprocess,sys
from pathlib import Path
def main():
 p=argparse.ArgumentParser()
 p.add_argument("--binary",default="target/release/perfectengine-benchmark")
 p.add_argument("--renderers",default="cpu,gpu")
 p.add_argument("--resolutions",default="800x600,1280x720,1920x1080")
 p.add_argument("--sample-counts",default="10000,100000,1000000")
 p.add_argument("--stress-count",type=int,default=2000000)
 p.add_argument("--include-stress",action="store_true")
 p.add_argument("--scenes",default="synthetic-sphere,synthetic-cube,high-overlap,large-splat")
 p.add_argument("--warmup-frames",type=int,default=30);p.add_argument("--measure-frames",type=int,default=120)
 p.add_argument("--output-dir",default="results/local/matrix");a=p.parse_args()
 binary=Path(a.binary).resolve()
 if not binary.is_file():p.error(f"binary does not exist: {binary}")
 out=Path(a.output_dir);out.mkdir(parents=True,exist_ok=True)
 resolutions=[tuple(map(int,x.lower().split("x"))) for x in a.resolutions.split(",")]
 counts=[int(x) for x in a.sample_counts.split(",")]
 if a.include_stress:counts.append(a.stress_count)
 records=[];errors=[]
 for renderer in a.renderers.split(","):
  for scene in a.scenes.split(","):
   for count in counts:
    for width,height in resolutions:
     tag=f"{renderer}-{scene}-{count}-{width}x{height}";dest=out/tag;dest.mkdir(parents=True,exist_ok=True)
     cmd=[str(binary),"--renderer",renderer,"--scene",scene,"--samples",str(count),"--width",str(width),"--height",str(height),"--warmup-frames",str(a.warmup_frames),"--measure-frames",str(a.measure_frames),"--output",str(dest/"summary.json")]
     try:
      subprocess.run(cmd,check=True);data=json.loads((dest/"summary.json").read_text());data["configuration_id"]=tag;records.append(data)
     except (subprocess.CalledProcessError,OSError,ValueError) as exc:
      failure={"configuration_id":tag,"error":str(exc),"command":cmd};errors.append(failure);(dest/"error.json").write_text(json.dumps(failure,indent=2))
 env={"os":platform.platform(),"architecture":platform.machine(),"logical_cpu_count":os.cpu_count(),"python":sys.version,"binary":str(binary),"runner_version":1,"warmup_frames":a.warmup_frames,"measure_frames":a.measure_frames}
 (out/"environment.json").write_text(json.dumps(env,indent=2));(out/"summary.json").write_text(json.dumps({"environment":"environment.json","results":records,"errors":errors},indent=2))
 with (out/"summary.csv").open("w",newline="") as f:
  fields=["configuration_id","renderer","scene","samples","width","height","status","initialization_ms"];w=csv.DictWriter(f,fieldnames=fields);w.writeheader()
  for r in records:w.writerow({k:r.get(k) for k in fields})
 if errors:sys.exit(1)
if __name__=="__main__":main()
