import Foundation
import Speech
import CloakChat

private struct Case: Codable { let target: String; let query: String }
@main enum Baseline {
  static func main() async throws {
    let paths = CommandLine.arguments
    let media = URL(fileURLWithPath:paths[1])
    let scratch = URL(fileURLWithPath:paths[2])
    let output = URL(fileURLWithPath:paths[3])
    struct Source: Decodable { let category: String; let name: String }
    struct Queries: Decodable { let images: [String:String?]; let audio:[String:String] }
    let base = media.deletingLastPathComponent()
    let sources=try JSONDecoder().decode([Source].self,from:Data(contentsOf:base.appendingPathComponent("manifest.json")))
    let prereg=try JSONDecoder().decode(Queries.self,from:Data(contentsOf:base.appendingPathComponent("preregister.json")))
    let questions=prereg.images.compactMapValues{$0}.merging(prereg.audio){x,_ in x}
    let textDir = scratch.appendingPathComponent("ocr-transcripts")
    try FileManager.default.createDirectory(at:textDir,withIntermediateDirectories:true)
    let locales = await SpeechTranscriber.installedLocales
    let locale = await SpeechTranscriber.supportedLocale(equivalentTo: Locale.current) ?? Locale(identifier:"en-US")
    let canTranscribe = locales.contains{$0.identifier.replacingOccurrences(of:"_",with:"-") == locale.identifier.replacingOccurrences(of:"_",with:"-")}
    var extracted:[String:Any] = [:]
    for c in sources {
      let url=media.appendingPathComponent(c.name)
      if url.pathExtension == "wav" && !canTranscribe {
        extracted[c.name]=["error":"No preinstalled speech asset for the current locale; offline transcription unavailable."]
        continue
      }
      do {
        let attachment = try await LocalAttachment.fromAsync(url:url)
        extracted[c.name]=["text":attachment.text]
        if !attachment.text.isEmpty {
          try attachment.text.write(to:textDir.appendingPathComponent(c.name+".txt"), atomically:true, encoding:.utf8)
        }
      } catch { extracted[c.name]=["error":error.localizedDescription] }
    }
    let index = LocalFolderRAGIndex(databaseURL:scratch.appendingPathComponent("baseline.sqlite"))
    let results=questions.sorted(by:{$0.key<$1.key}).map{ group, question in
      let accepted=Set(sources.filter{$0.category==group}.map(\.name))
      let hits=index.search(query:question,folders:[textDir.path],limit:1000)
      var names=[String]()
      for hit in hits {let name=URL(fileURLWithPath:hit.relativePath).deletingPathExtension().lastPathComponent; if !names.contains(name){names.append(name)}}
      return ["group":group,"query":question,"rank":names.firstIndex(where:{accepted.contains($0)}).map{$0+1} as Any? ?? NSNull(),"matches":names] as [String:Any]
    }
    let info: [String:Any] = ["installedSpeechLocales":locales.map(\.identifier),"speechLocale":locale.identifier,"extracted":extracted,"results":results]
    try JSONSerialization.data(withJSONObject:info, options:[.prettyPrinted,.sortedKeys]).write(to:output,options:.atomic)
  }
}

