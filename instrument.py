from pathlib import Path
import sys
root=Path(sys.argv[1]);head=sys.argv[2]=='head';p=root/'viewer/src/main.rs';s=p.read_text().replace('mod canvas;','mod canvas;\nmod paint_probe;',1)
s=s.replace('fn build(&mut self, ui: &mut Ui) {','fn build(&mut self, ui: &mut Ui) {\n        let _probe = paint_probe::Probe::start("build");',1)
s=s.replace('fn pre_input(&mut self, cx: &mut EventCx, target: Option<Id>, event: &Event) {','fn pre_input(&mut self, cx: &mut EventCx, target: Option<Id>, event: &Event) {\n        let _probe = paint_probe::Probe::start("input");',1)
s=s.replace('fn paint(&mut self, cx: &mut PaintCx) {','fn paint(&mut self, cx: &mut PaintCx) {\n        let mut probe = paint_probe::Probe::start("paint");',1)
s=s.replace('lane.paint(cx, &mut self.fonts, self.profile.draws());','let start = probe.mark(); lane.paint(cx, &mut self.fonts, self.profile.draws()); probe.lane(start);',1)
if head:
 s=s.replace('view.paint(cx, &mut self.fonts, area, self.chronology_track, &self.profile);','let start=probe.mark(); view.paint(cx, &mut self.fonts, area, self.chronology_track, &self.profile); probe.lane(start);',1)
 # rustfmt may split the call across lines
 if 'probe.lane(start)' not in s[s.index('if self.chronological {',s.index('fn paint(&mut self, cx: &mut PaintCx)')):s.index('self.hits.clear();',s.index('fn paint(&mut self, cx: &mut PaintCx)'))]:
  s=s.replace('                view.paint(\n','                let start=probe.mark();\n                view.paint(\n',1).replace('                    &self.profile,\n                    self.presentation.as_mut(),\n                );\n            }\n            return;','                    &self.profile,\n                    self.presentation.as_mut(),\n                );\n                probe.lane(start);\n            }\n            return;',1)
if head and 'probe.lane(start)' not in s[s.index('if self.chronological {',s.index('fn paint(&mut self, cx: &mut PaintCx)')):s.index('self.hits.clear();',s.index('fn paint(&mut self, cx: &mut PaintCx)'))]:
 s=s.replace('                    &self.profile,\n                );\n            }\n            return;','                    &self.profile,\n                );\n                probe.lane(start);\n            }\n            return;',1)
p.write_text(s)
if head:
 p=root/'viewer/src/chronology_view.rs';s=p.read_text().replace('    revision: u64,\n    wanted:','    revision: u64,\n    reported: u64,\n    wanted:',1).replace('            revision: 0,\n            wanted:','            revision: 0,\n            reported: 0,\n            wanted:',1)
 s=s.replace('        self.wanted = Some(key);','        eprintln!("REQUEST,{},{},{:?},{:?},{},{}",key.revision,key.viewport.track.index(),key.viewport.clock,key.viewport.rows,key.viewport.columns,crate::paint_probe::stamp());\n        self.wanted = Some(key);',1)
 s=s.replace('        self.painted = Some(Painted {','        if self.reported!=key.revision {self.reported=key.revision;eprintln!("READY,{},{},{},{},{}",key.revision,grid.width,grid.rows.len(),grid.cells.len(),crate::paint_probe::stamp());}\n        self.painted = Some(Painted {',1);p.write_text(s)
 p=root/'viewer/src/chronology.rs';s=p.read_text().replace('        scene.key = None;','        let _probe=crate::paint_probe::Probe::start("worker");\n        scene.key = None;',1).replace('        scene.key = Some(key.clone());','        scene.key = Some(key.clone());\n        eprintln!("WORKER,{},{}",key.revision,crate::paint_probe::stamp());',1);p.write_text(s)
